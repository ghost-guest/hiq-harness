#!/usr/bin/env python3
"""Packaged mobile-gateway acceptance for HIQ.app.

The test launches the bundled Dima app server and ``hiq-gateway`` in an
isolated home, then exercises the same path a phone uses: PWA assets, one-time
pairing, WebSocket authentication, session create/attach/send, a real model
turn, memory injection, history restore, admin boundaries and token revoke.

Python is test glue only. The gateway and agent runtime are the packaged Rust
binaries.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import socket
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

import websockets


ROOT = Path(__file__).resolve().parent.parent
MARKER = "HIQ_PHONE_OK"


def http(
    method: str,
    url: str,
    body: dict | None = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, bytes, dict[str, str]]:
    data = None
    request_headers = {"Content-Type": "application/json"} if body is not None else {}
    if headers:
        request_headers.update(headers)
    if body is not None:
        data = json.dumps(body).encode()
    request = urllib.request.Request(
        url, data=data, headers=request_headers, method=method
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return response.status, response.read(), dict(response.headers)
    except urllib.error.HTTPError as error:
        return error.code, error.read(), dict(error.headers)


def isolated_env(work: Path, bin_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    home = work / "home"
    dim_root = work / "dimroot"
    dim_home = work / "dimhome"
    workspace = work / "ws"
    for directory in (home, dim_root, dim_home, workspace):
        directory.mkdir(parents=True, exist_ok=True)
    # Dima refuses a socket directory that other local users can traverse.
    # The packaged bridge applies the same 0700 rule before spawning dimcode.
    os.chmod(dim_root, 0o700)
    access = work / "access.json"
    access.write_text(json.dumps({"mode": "full-access"}) + "\n", encoding="utf-8")
    env.update(
        {
            "HIQ_HOME": str(home),
            "HIQ_DIM_ROOT": str(dim_root),
            "HIQ_DIM_HOME": str(dim_home),
            "HIQ_DIM_SOCKET": str(dim_root / "daemon.sock"),
            "HIQ_DIM_BIN": str(bin_dir / "dimcode"),
            "HIQ_DIM_MODEL_CONFIG": str(ROOT / "resources" / "dima-models.json"),
            "HIQ_ACCESS_FILE": str(access),
            "HIQ_MEMORY_MCP": str(bin_dir / "hiq-memory-mcp"),
            "HIQ_TOOLS_MCP": str(bin_dir / "hiq-tools-mcp"),
            "HIQ_EXTERNAL_RUNNER": str(bin_dir / "hiq-external-runner"),
            "HIQ_AGENT_DESKTOP_BIN": str(bin_dir / "agent-desktop"),
            "HIQ_DIM_RPC_TIMEOUT_SECS": "600",
            "DIM_USER_AGENT": "hiq/gateway-e2e",
            "HIQ_GATEWAY_DEBUG": "1",
        }
    )
    return env


def wait_unix_socket(socket_path: Path, child: subprocess.Popen, timeout: float) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if child.poll() is not None:
            raise RuntimeError(f"dimcode exited with {child.returncode}")
        if socket_path.exists():
            probe = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                probe.settimeout(0.5)
                probe.connect(str(socket_path))
                return
            except OSError:
                pass
            finally:
                probe.close()
        time.sleep(0.2)
    raise TimeoutError(f"Dima socket did not become ready: {socket_path}")


def wait_json(path: Path, timeout: float) -> dict:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            value = json.loads(path.read_text(encoding="utf-8"))
            if value.get("pairingUrl") and value.get("secret"):
                return value
        except (OSError, json.JSONDecodeError):
            pass
        time.sleep(0.1)
    raise TimeoutError(f"gateway pairing file did not become ready: {path}")


def mode(path: Path) -> int:
    return stat.S_IMODE(path.stat().st_mode)


def non_loopback_ip() -> str | None:
    infos = socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET)
    for info in infos:
        candidate = info[4][0]
        if not candidate.startswith("127."):
            return candidate
    return None


async def connect_ws(url: str, token: str):
    return await websockets.connect(
        url,
        subprotocols=[f"hiq-token.{token}", "hiq-mobile"],
        max_size=8 * 1024 * 1024,
        open_timeout=15,
    )


async def receive_until(ws, predicate, timeout: float) -> tuple[dict, list[dict]]:
    deadline = time.time() + timeout
    seen: list[dict] = []
    while time.time() < deadline:
        raw = await asyncio.wait_for(
            ws.recv(), timeout=max(1, deadline - time.time())
        )
        message = json.loads(raw)
        seen.append(message)
        if predicate(message):
            return message, seen
    raise TimeoutError(
        "gateway event timeout; last messages: "
        + json.dumps(seen[-8:], ensure_ascii=False)[:4000]
    )


def event_of(message: dict) -> dict:
    return (
        message.get("notification", {})
        .get("params", {})
        .get("event", {})
    )


def assistant_text(messages: list[dict], session_id: str) -> str:
    deltas: list[str] = []
    for message in messages:
        params = message.get("notification", {}).get("params", {})
        if params.get("sessionId") not in (None, session_id):
            continue
        event = params.get("event", {})
        if event.get("type") == "step" and event.get("name") == "text":
            delta = event.get("data", {}).get("delta")
            if isinstance(delta, str):
                deltas.append(delta)
    return "".join(deltas)


async def wait_model_turn(
    ws, session_id: str, prompt: str, timeout: float
) -> tuple[list[dict], str]:
    await ws.send(
        json.dumps(
            {"type": "session_send", "sessionId": session_id, "text": prompt}
        )
    )
    sent, _ = await receive_until(
        ws, lambda message: message.get("type") == "session_sent", 30
    )
    if sent.get("ok") is False:
        raise RuntimeError(f"session_send failed: {sent}")

    seen: list[dict] = []
    deadline = time.time() + timeout
    while time.time() < deadline:
        raw = await asyncio.wait_for(
            ws.recv(), timeout=max(1, deadline - time.time())
        )
        message = json.loads(raw)
        seen.append(message)
        params = message.get("notification", {}).get("params", {})
        if params.get("sessionId") not in (None, session_id):
            continue
        event = event_of(message)
        if event.get("type") == "turn" and event.get("name") == "end":
            return seen, assistant_text(seen, session_id)
        if (
            message.get("notification", {}).get("method") == "session.state"
            and params.get("running") is False
            and assistant_text(seen, session_id)
        ):
            return seen, assistant_text(seen, session_id)
    raise TimeoutError(
        f"model turn did not finish in {timeout}s: "
        + json.dumps(seen[-8:], ensure_ascii=False)[:4000]
    )


async def main_async(args: argparse.Namespace) -> int:
    app = Path(args.app).resolve()
    bin_dir = app / "Contents" / "Resources" / "bin"
    required = {
        "dimcode": bin_dir / "dimcode",
        "hiq-gateway": bin_dir / "hiq-gateway",
        "hiq-memory-mcp": bin_dir / "hiq-memory-mcp",
    }
    missing = [name for name, path in required.items() if not os.access(path, os.X_OK)]
    if missing:
        raise SystemExit(f"packaged binaries missing: {missing}")

    work = Path(args.work or tempfile.mkdtemp(prefix="hiq-gateway-e2e."))
    work.mkdir(parents=True, exist_ok=True)
    env = isolated_env(work, bin_dir)
    socket_path = work / "dimroot" / "daemon.sock"
    workspace = work / "ws"
    dim_log = (work / "dimcode.log").open("w")
    gateway_log = (work / "gateway.log").open("w")
    dim: subprocess.Popen | None = None
    gateway: subprocess.Popen | None = None
    result: dict = {"work": str(work), "passes": [], "skips": []}

    try:
        dim = subprocess.Popen(
            [
                str(bin_dir / "dimcode"),
                "app-server",
                "--model-config",
                str(ROOT / "resources" / "dima-models.json"),
                "--home",
                str(work / "dimhome"),
                "--unix",
                str(socket_path),
                "--no-ws",
            ],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=dim_log,
            stderr=subprocess.STDOUT,
        )
        wait_unix_socket(socket_path, dim, 90)
        print("PASS isolated Dima app server")
        result["passes"].append("dimcode.app_server")

        gateway = subprocess.Popen(
            [
                str(bin_dir / "hiq-gateway"),
                "--bind",
                "0.0.0.0",
                "--port",
                "0",
                "--cwd",
                str(workspace),
                "--dim-socket",
                str(socket_path),
            ],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=gateway_log,
            stderr=subprocess.STDOUT,
        )
        session_file = work / "home" / "gateway" / "session.json"
        pairing = wait_json(session_file, 30)
        if mode(session_file) != 0o600:
            raise AssertionError(f"session.json mode is {oct(mode(session_file))}")
        public_url = pairing["publicUrl"]
        port = int(public_url.rsplit(":", 1)[1])
        base = f"http://127.0.0.1:{port}"
        print(f"PASS gateway pairing file (port {port})")
        result["passes"].append("gateway.start_pairing")

        for path in (
            "/",
            "/app.css",
            "/app.js",
            "/vendor/pico.min.css",
            "/manifest.webmanifest",
            "/sw.js",
            "/icon-192.png",
            "/icon-512.png",
        ):
            status, body, _ = http("GET", base + path)
            if status != 200 or not body:
                raise AssertionError(f"GET {path}: {status}, {len(body)} bytes")
        status, body, _ = http("GET", base + "/api/status")
        status_body = json.loads(body)
        if status != 200 or not status_body.get("ok"):
            raise AssertionError(f"/api/status: {status} {body[:500]}")
        print("PASS PWA shell and status API")
        result["passes"].append("gateway.pwa_assets")

        status, body, _ = http(
            "POST",
            base + "/api/pair",
            {"secret": pairing["secret"], "deviceName": "e2e-phone"},
        )
        if status != 200:
            raise AssertionError(f"pair failed: {status} {body[:500]}")
        pair = json.loads(body)["pair"]
        token = pair["token"]
        device_id = pair["deviceId"]
        status, _, _ = http(
            "POST",
            base + "/api/pair",
            {"secret": pairing["secret"], "deviceName": "replay"},
        )
        if status != 401:
            raise AssertionError(f"pairing secret replay returned {status}, not 401")
        devices_path = work / "home" / "gateway" / "devices.json"
        if mode(devices_path) != 0o600:
            raise AssertionError(f"devices.json mode is {oct(mode(devices_path))}")
        devices_text = devices_path.read_text(encoding="utf-8")
        if token in devices_text:
            raise AssertionError("raw device token was persisted")
        print("PASS one-time pairing and hashed device token")
        result["passes"].append("gateway.pairing_once_hashed")

        ws = await connect_ws(f"ws://127.0.0.1:{port}/ws", token)
        hello = json.loads(await asyncio.wait_for(ws.recv(), 10))
        if hello.get("type") != "hello":
            raise AssertionError(f"missing websocket hello: {hello}")
        await ws.send(json.dumps({"type": "ping"}))
        pong = json.loads(await asyncio.wait_for(ws.recv(), 10))
        if pong.get("type") != "pong":
            raise AssertionError(f"missing websocket pong: {pong}")
        await ws.send(json.dumps({"type": "session_new", "cwd": str(workspace)}))
        created, _ = await receive_until(
            ws, lambda message: message.get("type") == "session_created", 90
        )
        session_id = created.get("result", {}).get("sessionId")
        if not session_id:
            raise AssertionError(f"session_new failed: {created}")
        await ws.send(
            json.dumps({"type": "session_attach", "sessionId": session_id})
        )
        await receive_until(
            ws, lambda message: message.get("type") == "session_attached", 30
        )
        print("PASS WebSocket hello/ping/session create/attach")
        result["passes"].append("gateway.websocket_session")

        prompt = (
            "请调用 memory_write，写入 project 记忆："
            "scope=project, type=project, title=\"HIQ Phone E2E\", "
            "body=\"phone gateway works\"。完成后只回复："
            + MARKER
        )
        events, text = await wait_model_turn(ws, session_id, prompt, 240)
        if MARKER not in text:
            raise AssertionError(
                "assistant text missing marker: "
                + json.dumps(events[-10:], ensure_ascii=False)[:5000]
            )
        memory_file = workspace / ".hiq" / "memory.json"
        if not memory_file.is_file():
            raise AssertionError("gateway model turn did not write project memory")
        memory = json.loads(memory_file.read_text(encoding="utf-8"))
        if not any(
            entry.get("title") == "HIQ Phone E2E"
            and entry.get("body") == "phone gateway works"
            for entry in memory.get("entries", [])
        ):
            raise AssertionError(f"unexpected memory file: {memory}")
        print("PASS real model turn, streaming assistant text and memory tool")
        result["passes"].append("gateway.real_model_memory")

        await ws.close()
        ws = await connect_ws(f"ws://127.0.0.1:{port}/ws", token)
        await asyncio.wait_for(ws.recv(), 10)
        await ws.send(
            json.dumps(
                {"type": "session_history", "sessionId": session_id, "limit": 80}
            )
        )
        history, _ = await receive_until(
            ws, lambda message: message.get("type") == "session_history", 30
        )
        history_text = json.dumps(history, ensure_ascii=False)
        if MARKER not in history_text and "HIQ Phone E2E" not in history_text:
            raise AssertionError(f"history missing turn: {history_text[:5000]}")
        print("PASS reconnect and session history")
        result["passes"].append("gateway.history_reconnect")

        status, _, _ = http("GET", base + "/admin/devices")
        if status != 403:
            raise AssertionError(f"/admin/devices without secret returned {status}")
        current = json.loads(session_file.read_text(encoding="utf-8"))
        admin_headers = {"x-hiq-pairing": current["secret"]}
        status, body, _ = http(
            "GET", base + "/admin/devices", headers=admin_headers
        )
        if status != 200:
            raise AssertionError(f"/admin/devices with secret returned {status}: {body}")
        lan_ip = non_loopback_ip()
        if lan_ip:
            status, _, _ = http(
                "GET",
                f"http://{lan_ip}:{port}/admin/devices",
                headers=admin_headers,
            )
            if status != 403:
                raise AssertionError(
                    f"non-loopback /admin/devices returned {status}, not 403"
                )
            print("PASS admin secret and loopback boundary")
        else:
            print("SKIP non-loopback admin check (no non-loopback IPv4 address)")
            result["skips"].append("gateway.admin_loopback")
        result["passes"].append("gateway.admin_boundary")

        status, body, _ = http(
            "DELETE",
            base + "/admin/devices/" + device_id,
            headers=admin_headers,
        )
        if status != 200:
            raise AssertionError(f"revoke returned {status}: {body}")
        await ws.close()
        rejected = False
        try:
            revoked = await connect_ws(f"ws://127.0.0.1:{port}/ws", token)
            try:
                await asyncio.wait_for(revoked.recv(), 5)
            finally:
                await revoked.close()
        except Exception:
            rejected = True
        if not rejected:
            raise AssertionError("revoked token still opened a WebSocket")
        print("PASS device revoke rejects old token")
        result["passes"].append("gateway.revoke")

        result["ok"] = True
        (work / "gateway-e2e-result.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        print(f"PASS gateway E2E evidence={work}")
        return 0
    finally:
        gateway_log.close()
        dim_log.close()
        for process in (gateway, dim):
            if process is None or process.poll() is not None:
                continue
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--app",
        default=str(ROOT / "dist" / "HIQ.app"),
        help="assembled HIQ.app to test",
    )
    parser.add_argument("--work", help="evidence directory")
    args = parser.parse_args()
    try:
        return asyncio.run(main_async(args))
    except Exception as error:
        print(f"FAIL gateway E2E: {error}", file=sys.stderr)
        raise


if __name__ == "__main__":
    sys.exit(main())
