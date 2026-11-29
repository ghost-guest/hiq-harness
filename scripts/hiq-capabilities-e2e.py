#!/usr/bin/env python3
"""End-to-end acceptance for the packaged HIQ runtime.

This script intentionally uses the binaries inside an assembled ``HIQ.app``.
It starts an isolated Dima daemon, installs the Rust and Go example plugins,
then exercises the real model turn, memory, personas, browser MCP and external
agent runner. Python is test glue only; it is not part of the product runtime.
"""

from __future__ import annotations

import argparse
import functools
import http.server
import json
import os
import select
import shutil
import signal
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent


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
        self.lock = threading.Lock()
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()
        self.next_id = 0

    def _read_stdout(self):
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            try:
                message = json.loads(line)
            except json.JSONDecodeError:
                continue
            with self.lock:
                self.messages.append(message)

    def _read_stderr(self):
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr.append(line.rstrip())

    def send(self, message: dict):
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(message, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()

    def request(self, command: dict, timeout: float = 600) -> dict:
        self.next_id += 1
        request_id = str(self.next_id)
        self.send({"id": request_id, **command})
        deadline = time.time() + timeout
        while time.time() < deadline:
            with self.lock:
                for index, message in enumerate(self.messages):
                    if (
                        str(message.get("id")) == request_id
                        and message.get("type") == "response"
                    ):
                        return self.messages.pop(index)
            if self.proc.poll() is not None:
                raise RuntimeError(
                    "bridge exited\n" + "\n".join(self.stderr[-50:])
                )
            time.sleep(0.05)
        raise TimeoutError(f"bridge response timed out: {command}")

    def wait_type(self, event_type: str, timeout: float = 600) -> dict:
        deadline = time.time() + timeout
        while time.time() < deadline:
            with self.lock:
                for message in self.messages:
                    if message.get("type") == event_type:
                        return message
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"bridge exited waiting for {event_type}\n"
                    + "\n".join(self.stderr[-50:])
                )
            time.sleep(0.05)
        raise TimeoutError(f"bridge event timed out: {event_type}")

    def clear_messages(self):
        with self.lock:
            self.messages.clear()

    def snapshot_messages(self) -> list[dict]:
        with self.lock:
            return list(self.messages)

    def close(self):
        try:
            if self.proc.stdin is not None:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()


class McpClient:
    def __init__(self, binary: Path, env: dict[str, str], cwd: Path):
        self.proc = subprocess.Popen(
            [str(binary)],
            cwd=cwd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.next_id = 0
        self.request(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "hiq-capabilities-e2e", "version": "1"},
            },
        )
        self.send(
            {
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {},
            }
        )

    def send(self, message: dict):
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(message, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()

    def request(self, method: str, params: dict, timeout: float = 180) -> dict:
        self.next_id += 1
        request_id = self.next_id
        self.send(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "method": method,
                "params": params,
            }
        )
        deadline = time.time() + timeout
        assert self.proc.stdout is not None
        while time.time() < deadline:
            ready, _, _ = select.select([self.proc.stdout], [], [], 0.5)
            if not ready:
                continue
            line = self.proc.stdout.readline()
            if not line:
                assert self.proc.stderr is not None
                raise RuntimeError(
                    "MCP process exited\n" + self.proc.stderr.read()[-4000:]
                )
            message = json.loads(line)
            if message.get("id") == request_id:
                if "error" in message:
                    raise RuntimeError(f"MCP {method} failed: {message['error']}")
                return message["result"]
        raise TimeoutError(f"MCP request timed out: {method}")

    def tools(self) -> list[str]:
        result = self.request("tools/list", {})
        return [tool["name"] for tool in result["tools"]]

    def call_text(self, name: str, arguments: dict) -> str:
        result = self.request(
            "tools/call", {"name": name, "arguments": arguments}
        )
        if result.get("isError"):
            raise RuntimeError(f"{name} returned an error: {result}")
        return result["content"][0]["text"]

    def close(self):
        try:
            if self.proc.stdin is not None:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.terminate()


def isolated_env(work: Path, bin_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    home = work / "home"
    dim_root = work / "dimroot"
    dim_home = work / "dimhome"
    temp_dir = work / "tmp"
    for directory in (home, dim_root, dim_home, work / "ws", temp_dir):
        directory.mkdir(parents=True, exist_ok=True)
    (work / "access.json").write_text(
        json.dumps({"mode": "full-access"}) + "\n", encoding="utf-8"
    )
    env.update(
        {
            "HIQ_HOME": str(home),
            "HIQ_DIM_ROOT": str(dim_root),
            "HIQ_DIM_HOME": str(dim_home),
            "HIQ_DIM_SOCKET": str(dim_root / "daemon.sock"),
            "HIQ_DIM_BIN": str(bin_dir / "dimcode"),
            "HIQ_DIM_MODEL_CONFIG": str(ROOT / "resources" / "dima-models.json"),
            "HIQ_ACCESS_FILE": str(work / "access.json"),
            "HIQ_MEMORY_MCP": str(bin_dir / "hiq-memory-mcp"),
            "HIQ_TOOLS_MCP": str(bin_dir / "hiq-tools-mcp"),
            "HIQ_EXTERNAL_RUNNER": str(bin_dir / "hiq-external-runner"),
            "HIQ_AGENT_DESKTOP_BIN": str(bin_dir / "agent-desktop"),
            "HIQ_XERJ_BIN": str(bin_dir / "xerj"),
            "HIQ_XERJ_DATA_DIR": str(work / "xerj"),
            "HIQ_XERJ_PORT": str(free_port()),
            # chromiumoxide stores its profile under TMPDIR. The packaged
            # browser test must not share the profile of a HIQ instance or a
            # previous run, or Chrome aborts on its SingletonLock.
            "TMPDIR": str(temp_dir),
            "HIQ_DIM_RPC_TIMEOUT_SECS": "600",
            "DIM_USER_AGENT": "hiq/e2e",
        }
    )
    return env


def free_port() -> int:
    # XERJ binds BASE (Elasticsearch-compatible), BASE+1 (native REST) and
    # BASE+2 (gRPC). Probe all three, otherwise a free BASE can still fail.
    for base in range(20000, 60000, 3):
        if all(port_is_free(base + offset) for offset in range(3)):
            return base
    raise RuntimeError("no free three-port range for XERJ")


def port_is_free(port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        try:
            listener.bind(("127.0.0.1", port))
        except OSError:
            return False
        return True


def one_shot(binary: Path, env: dict[str, str], cwd: Path, *args: str) -> dict:
    result = subprocess.run(
        [str(binary), *args],
        cwd=cwd,
        env=env,
        text=True,
        capture_output=True,
        timeout=300,
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"{' '.join(args)} failed ({result.returncode})\n"
            f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
        )
    return json.loads(result.stdout)


def turn_text(events: list[dict]) -> str:
    parts = []
    for event in events:
        if event.get("type") != "message_update":
            continue
        delta = (event.get("assistantMessageEvent") or {}).get("delta")
        if delta:
            parts.append(delta)
    return "".join(parts)


def assert_tool_names(events: list[dict], prefixes: tuple[str, ...]) -> list[str]:
    names = [
        event.get("toolName", "")
        for event in events
        if event.get("type") == "tool_execution_start"
    ]
    missing = [
        prefix for prefix in prefixes if not any(prefix in name for name in names)
    ]
    if missing:
        raise AssertionError(
            f"missing tool prefixes {missing}; tools actually called: {names}"
        )
    return names


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        pass


def start_http_server(directory: Path):
    handler = functools.partial(QuietHandler, directory=str(directory))
    server = socketserver.TCPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_address[1]


def http_json(url: str) -> dict:
    with urllib.request.urlopen(url, timeout=20) as response:
        return json.loads(response.read())


def run_external_agents(
    bridge_binary: Path,
    env: dict[str, str],
    cwd: Path,
    agents: list[str],
) -> dict[str, str]:
    outputs = {}
    for agent in agents:
        marker = f"HIQ_EXTERNAL_{agent.upper()}_OK"
        agent_env = env
        if agent == "opencode":
            # The adapter is what this test owns. OpenCode itself resolves the
            # model from user configuration, and a failing global endpoint
            # would otherwise turn an adapter regression and a provider outage
            # into the same red result. Point this child at HIQ's local,
            # OpenAI-compatible gateway and leave the real user config alone.
            agent_env = env.copy()
            agent_env.update(
                {
                    "OPENCODE_CONFIG_CONTENT": json.dumps(
                        {
                            "$schema": "https://opencode.ai/config.json",
                            "model": "magpie/auto/deepseek-v4.1-flash",
                            "provider": {
                                "magpie": {
                                    "npm": "@ai-sdk/openai-compatible",
                                    "name": "HIQ E2E gateway",
                                    "options": {
                                        "baseURL": os.environ.get(
                                            "HIQ_E2E_OPENCODE_BASE_URL",
                                            "http://127.0.0.1:3425/v1",
                                        ),
                                        "apiKey": "hiq-e2e",
                                    },
                                    "models": {
                                        "auto/deepseek-v4.1-flash": {
                                            "name": "DeepSeek V4.1 Flash"
                                        }
                                    },
                                }
                            },
                        }
                    ),
                    "OPENCODE_PURE": "1",
                    "OPENCODE_DISABLE_AUTOUPDATE": "1",
                }
            )
        started = one_shot(
            bridge_binary,
            agent_env,
            cwd,
            "capability",
            "call",
            "external.start",
            json.dumps(
                {
                    "agent": agent,
                    "cwd": str(cwd),
                    "prompt": f"Reply with exactly {marker} and do nothing else.",
                    "accessMode": "full-access",
                },
                ensure_ascii=False,
            ),
        )
        task = started["result"]["task"]
        task_id = task["id"]
        deadline = time.time() + 180
        while time.time() < deadline:
            status = one_shot(
                bridge_binary,
                agent_env,
                cwd,
                "capability",
                "call",
                "external.status",
                json.dumps({"id": task_id}),
            )["result"]
            if status["state"] in {"completed", "failed", "cancelled"}:
                break
            time.sleep(2)
        else:
            raise TimeoutError(f"external agent {agent} did not finish in 180s")
        read = one_shot(
            bridge_binary,
            agent_env,
            cwd,
            "capability",
            "call",
            "external.read",
            json.dumps({"id": task_id, "maxBytes": 16384}),
        )["result"]
        if status["state"] != "completed" or status.get("exitCode") != 0:
            raise AssertionError(f"external agent {agent} failed: {status}")
        if marker not in read["output"]:
            raise AssertionError(
                f"external agent {agent} missing {marker}: {read['output'][-2000:]}"
            )
        outputs[agent] = read["output"]
        print(f"PASS external-agent {agent} {task_id}")
    return outputs


def run_xerj_smoke(bin_dir: Path, env: dict[str, str], workspace: Path, work: Path) -> dict:
    """Exercise the packaged XERJ launcher, node and search path."""
    data_dir = work / "xerj"
    port = env["HIQ_XERJ_PORT"]
    client = McpClient(bin_dir / "hiq-xerj", env, workspace)
    launch = data_dir / "node.launch.json"
    try:
        names = client.tools()
        required = {"xerj_search", "xerj_status", "xerj_memory_store"}
        assert required <= set(names), sorted(required - set(names))
        status = client.call_text("xerj_status", {})
        assert "is UP" in status, status[-2000:]
        if launch.exists():
            port = json.loads(launch.read_text(encoding="utf-8")).get("port", port)

        corpus = work / "xerj-corpus"
        corpus.mkdir()
        (corpus / "probe.rs").write_text(
            'fn xerj_hiq_probe() -> &\'static str { "HIQ_XERJ_PLUGIN_OK" }\n',
            encoding="utf-8",
        )
        indexed = subprocess.run(
            [
                str(bin_dir / "xerj"),
                "autoindex",
                str(corpus),
                "--url",
                f"http://127.0.0.1:{port}",
                "--prefix",
                "hiq-e2e",
                "--no-graph",
                "--no-semantic",
                "--workers",
                "2",
                "--max-minutes",
                "0",
            ],
            cwd=workspace,
            env=env,
            text=True,
            capture_output=True,
            timeout=180,
        )
        if indexed.returncode != 0:
            raise RuntimeError(
                f"xerj autoindex failed ({indexed.returncode})\n"
                f"stdout:\n{indexed.stdout}\nstderr:\n{indexed.stderr}"
            )
        searched = client.call_text(
            "xerj_search",
            {"prefix": "hiq-e2e", "query": "xerj_hiq_probe", "size": 1},
        )
        assert "xerj_hiq_probe" in searched and "hiq-e2e-docs" in searched, (
            searched[-2000:]
        )
        print("PASS XERJ packaged launcher/node/autoindex/search")
        return {"port": port, "tools": len(names), "dataDir": str(data_dir)}
    finally:
        client.close()
        if launch.exists():
            try:
                pid = json.loads(launch.read_text(encoding="utf-8")).get("pid")
                if isinstance(pid, int):
                    os.kill(pid, signal.SIGTERM)
            except (OSError, ValueError):
                pass


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--app",
        default=str(ROOT / "dist" / "HIQ.app"),
        help="assembled HIQ.app to test",
    )
    parser.add_argument(
        "--work",
        help="evidence directory (default: a new /tmp/hiq-capabilities-e2e.*)",
    )
    parser.add_argument(
        "--agents",
        default="codex",
        help="comma-separated external agents, or empty to skip",
    )
    parser.add_argument(
        "--clean",
        action="store_true",
        help="delete the isolated evidence directory on success",
    )
    args = parser.parse_args()

    app = Path(args.app).resolve()
    bin_dir = app / "Contents" / "Resources" / "bin"
    bridge_binary = bin_dir / "dima-bridge"
    required = [
        bridge_binary,
        bin_dir / "dimcode",
        bin_dir / "hiq-memory-mcp",
        bin_dir / "hiq-tools-mcp",
        bin_dir / "hiq-external-runner",
        bin_dir / "agent-desktop",
        bin_dir / "hiq-xerj",
        bin_dir / "xerj",
    ]
    missing = [str(path) for path in required if not os.access(path, os.X_OK)]
    if missing:
        raise SystemExit(f"packaged binaries missing: {missing}")

    work = Path(args.work or tempfile.mkdtemp(prefix="hiq-capabilities-e2e."))
    work.mkdir(parents=True, exist_ok=True)
    env = isolated_env(work, bin_dir)
    workspace = work / "ws"
    bridge = Bridge(bridge_binary, env, workspace)
    browser_server = None
    result: dict = {"work": str(work), "passes": []}

    try:
        state = bridge.request({"type": "get_state"})
        assert state.get("success"), state
        print("PASS bridge get_state")
        result["passes"].append("bridge.get_state")

        for plugin in ("hiq-echo-rust", "hiq-echo-go"):
            installed = one_shot(
                bridge_binary,
                env,
                workspace,
                "plugin",
                "call",
                "plugin.install",
                json.dumps({"source": {"path": str(ROOT / "plugins" / plugin)}}),
            )
            assert installed.get("ok"), installed
        listing = one_shot(
            bridge_binary, env, workspace, "plugin", "list"
        ).get("result", [])
        runtimes = {}
        for item in listing:
            for candidate in item.get("candidates", []):
                if candidate.get("id") in {"hiq-echo-rust", "hiq-echo-go"}:
                    runtimes[candidate["id"]] = candidate.get("hiqRuntime")
        assert runtimes == {"hiq-echo-rust": "rust", "hiq-echo-go": "go"}, runtimes
        print(f"PASS plugins installed runtimes={runtimes}")
        result["plugins"] = runtimes
        result["passes"].append("plugins.install_list_runtime")

        result["xerj"] = run_xerj_smoke(bin_dir, env, workspace, work)
        result["passes"].append("xerj.launcher_node_search")

        # Dima materializes plugin tools when a session is created. The bridge
        # created its first session during get_state, before the plugins
        # existed, so enter a new session after installation.
        plugin_session = bridge.request({"type": "new_session"})
        assert plugin_session.get("success"), plugin_session

        prompt = (
            "必须直接调用两个 MCP 插件工具，不要调用 codemode："
            "hiq-echo-go 的 echo 工具，text=go-ok；"
            "hiq-echo-rust 的 echo 工具，text=rust-ok。"
            "完成后只回复：GO:go-ok RUST:rust-ok"
        )
        bridge.clear_messages()
        response = bridge.request({"type": "prompt", "message": prompt})
        assert response.get("success"), response
        bridge.wait_type("agent_settled", 300)
        events = bridge.snapshot_messages()
        tools = assert_tool_names(
            events, ("mcp_hiq_echo_go_", "mcp_hiq_echo_rust_")
        )
        text = turn_text(events)
        assert "GO:go-ok" in text and "RUST:rust-ok" in text, text[-2000:]
        print(f"PASS real model turn called {len(tools)} tools")
        result["plugin_tools"] = tools
        result["passes"].append("plugins.real_model_turn")

        write = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "memory.write",
            json.dumps(
                {
                    "scope": "project",
                    "cwd": str(workspace),
                    "type": "project",
                    "title": "HIQ E2E deploy region",
                    "body": "The deploy region code is HKG-E2E.",
                }
            ),
        )
        memory_id = write["result"]["entry"]["id"]
        memory_mcp = McpClient(bin_dir / "hiq-memory-mcp", env, workspace)
        memory_tools = memory_mcp.tools()
        assert {"memory_read", "memory_write", "memory_delete"} <= set(memory_tools)
        memory_text = memory_mcp.call_text("memory_read", {"ids": [memory_id]})
        assert "HKG-E2E" in memory_text, memory_text
        memory_mcp.close()
        print("PASS memory MCP read/write surface")
        result["passes"].append("memory.mcp")

        new_session = bridge.request({"type": "new_session"})
        assert new_session.get("success"), new_session
        bridge.clear_messages()
        recall_prompt = (
            f"请调用 memory_read，读取项目记忆 id={memory_id}，"
            "然后只输出其中的部署区域代码。"
        )
        prompt_response = bridge.request(
            {"type": "prompt", "message": recall_prompt}
        )
        assert prompt_response.get("success"), prompt_response
        bridge.wait_type("agent_settled", 300)
        recall_events = bridge.snapshot_messages()
        recall_text = turn_text(recall_events)
        assert "HKG-E2E" in recall_text, recall_text[-2000:]
        print("PASS new-session memory recall")
        result["passes"].append("memory.new_session_recall")

        persona = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "persona.save",
            json.dumps(
                {
                    "cwd": str(workspace),
                    "enabled": True,
                    "default": True,
                    "persona": {
                        "id": "reviewer",
                        "name": "HIQ Reviewer",
                        "description": "read-only review role",
                        "prompt": "Begin every response with ROLE_MARKER. Review code and report findings.",
                        "tools": ["read", "grep"],
                        "enabled": True,
                        "source": "project",
                    },
                }
            ),
        )
        assert persona["result"]["persona"]["id"] == "reviewer", persona
        personas = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "persona.list",
            json.dumps({"cwd": str(workspace)}),
        )["result"]["personas"]
        assert any(
            item["id"] == "reviewer" and item["tools"] == ["read", "grep"]
            for item in personas
        ), personas
        print("PASS persona save/list/tool narrowing metadata")
        result["passes"].append("persona.lifecycle")

        role_session = bridge.request({"type": "new_session"})
        assert role_session.get("success"), role_session
        bridge.clear_messages()
        role_prompt = bridge.request(
            {
                "type": "prompt",
                "message": "Follow your role instruction exactly, then say ready.",
            }
        )
        assert role_prompt.get("success"), role_prompt
        bridge.wait_type("agent_settled", 300)
        role_text = turn_text(bridge.snapshot_messages())
        assert "ROLE_MARKER" in role_text, role_text[-2000:]
        print("PASS project default persona injected into a new session")
        result["passes"].append("persona.new_session_prompt")

        explicit_persona = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "persona.save",
            json.dumps(
                {
                    "cwd": str(workspace),
                    "enabled": True,
                    "default": False,
                    "persona": {
                        "id": "architect",
                        "name": "HIQ Architect",
                        "description": "explicit @-selected role",
                        "prompt": (
                            "Begin every response with EXPLICIT_ROLE_MARKER. "
                            "Then answer the request."
                        ),
                        "enabled": True,
                        "source": "project",
                    },
                }
            ),
        )
        assert explicit_persona["result"]["persona"]["id"] == "architect", explicit_persona
        selected = bridge.request(
            {"type": "set_persona", "personaId": "architect"}
        )
        assert selected.get("success"), selected
        explicit_session = bridge.request({"type": "new_session"})
        assert explicit_session.get("success"), explicit_session
        assert explicit_session["data"]["sessionId"], explicit_session
        assert explicit_session["data"]["sessionFile"], explicit_session
        bridge.clear_messages()
        explicit_prompt = bridge.request(
            {
                "type": "prompt",
                "message": "Reply with your role marker only and do nothing else.",
            }
        )
        assert explicit_prompt.get("success"), explicit_prompt
        bridge.wait_type("agent_settled", 300)
        explicit_text = turn_text(bridge.snapshot_messages())
        assert "EXPLICIT_ROLE_MARKER" in explicit_text, explicit_text[-2000:]
        print("PASS explicit @-selected persona bound at session.create")
        result["passes"].append("persona.explicit_selection")

        browser_dir = work / "browser"
        browser_dir.mkdir()
        (browser_dir / "index.html").write_text(
            "<!doctype html><meta charset=utf-8>"
            "<input id=name><button id=go "
            "onclick=\"document.getElementById('out').textContent="
            "'hello '+document.getElementById('name').value\">Go</button>"
            "<div id=out></div>",
            encoding="utf-8",
        )
        browser_server, port = start_http_server(browser_dir)
        tools = McpClient(bin_dir / "hiq-tools-mcp", env, workspace)
        tool_names = tools.tools()
        required_tools = {
            "browser_open",
            "browser_type",
            "browser_click",
            "browser_eval",
            "browser_close",
            "desktop_status",
            "desktop_snapshot",
            "external_agent_start",
        }
        assert required_tools <= set(tool_names), sorted(required_tools - set(tool_names))
        tools.call_text(
            "browser_open", {"url": f"http://127.0.0.1:{port}/index.html"}
        )
        tools.call_text(
            "browser_type", {"selector": "#name", "text": "HIQ"}
        )
        tools.call_text("browser_click", {"selector": "#go"})
        evaluated = json.loads(
            tools.call_text(
                "browser_eval",
                {"expression": 'document.getElementById("out").textContent'},
            )
        )
        assert evaluated.get("result") == "hello HIQ", evaluated
        desktop = json.loads(tools.call_text("desktop_status", {}))
        assert desktop.get("ok"), desktop
        assert (
            desktop.get("data", {})
            .get("permissions", {})
            .get("accessibility", {})
            .get("state")
            == "granted"
        ), desktop
        tools.call_text("browser_close", {})
        tools.close()
        print(
            "PASS browser MCP open/type/click/eval/close and desktop status"
        )
        result["passes"].append("browser_and_computer_status")

        mobile = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "mobile.start",
            json.dumps({"cwd": str(workspace)}),
        )["result"]
        if not mobile.get("running") or not mobile.get("pairing"):
            raise AssertionError(f"mobile.start did not return a gateway: {mobile}")
        public_url = mobile["publicUrl"]
        status = http_json(public_url + "/api/status")
        if not status.get("ok"):
            raise AssertionError(f"mobile gateway status: {status}")
        stopped = one_shot(
            bridge_binary,
            env,
            workspace,
            "capability",
            "call",
            "mobile.stop",
            "{}",
        )["result"]
        if not stopped.get("stopped"):
            raise AssertionError(f"mobile.stop did not stop a gateway: {stopped}")
        print("PASS settings mobile.start/status/mobile.stop")
        result["passes"].append("mobile.capability_start_stop")

        agents = [item for item in args.agents.split(",") if item.strip()]
        if agents:
            result["external_agents"] = run_external_agents(
                bridge_binary, env, workspace, agents
            )
            result["passes"].append("external_agents")
        else:
            print("SKIP external agents (--agents '')")

        result["ok"] = True
        (work / "e2e-result.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2)
        )
        print(f"PASS capabilities E2E evidence={work}")
        if args.clean:
            shutil.rmtree(work, ignore_errors=True)
        return 0
    finally:
        if browser_server is not None:
            browser_server.shutdown()
        bridge.close()
        if bridge.stderr:
            (work / "bridge.stderr.log").write_text("\n".join(bridge.stderr))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:
        print(f"FAIL {error}", file=sys.stderr)
        raise
