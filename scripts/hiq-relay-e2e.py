#!/usr/bin/env python3
"""Packaged self-hosted relay acceptance for HIQ.

The test starts the bundled Dima app server, a standalone ``hiq-relay`` and
``hiq-gateway`` in an isolated home. It then exercises the complete public
path: relay PWA proxy, one-time join, desktop approval through the 0600
control socket, and an authenticated phone WebSocket reaching the real
gateway session protocol.

Python is test glue only; production transport is the packaged Rust binaries.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import re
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
        with urllib.request.urlopen(request, timeout=35) as response:
            return response.status, response.read(), dict(response.headers)
    except urllib.error.HTTPError as error:
        return error.code, error.read(), dict(error.headers)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return int(probe.getsockname()[1])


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


def wait_regex(path: Path, pattern: re.Pattern[str], timeout: float) -> re.Match[str]:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            match = pattern.search(path.read_text(encoding="utf-8"))
        except OSError:
            match = None
        if match:
            return match
        time.sleep(0.1)
    raise TimeoutError(f"log did not match {pattern.pattern!r}: {path}")


def wait_json(path: Path, predicate, timeout: float) -> dict:
    deadline = time.time() + timeout
    last: object = None
    while time.time() < deadline:
        try:
            value = json.loads(path.read_text(encoding="utf-8"))
            last = value
            if isinstance(value, dict) and predicate(value):
                return value
        except (OSError, json.JSONDecodeError):
            pass
        time.sleep(0.15)
    raise TimeoutError(f"json condition timed out: {path}; last={last!r}")


def mode(path: Path) -> int:
    return stat.S_IMODE(path.stat().st_mode)


def control(home: Path, request: dict) -> dict:
    path = home / "gateway" / "control.sock"
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(30)
    client.connect(str(path))
    client.sendall((json.dumps(request) + "\n").encode())
    chunks = bytearray()
    while b"\n" not in chunks:
        chunk = client.recv(4096)
        if not chunk:
            break
        chunks.extend(chunk)
    client.close()
    reply = json.loads(bytes(chunks).decode().strip())
    if reply.get("ok") is not True:
        raise RuntimeError(f"control socket rejected {request}: {reply}")
    return reply


async def main_async(args: argparse.Namespace) -> int:
    app = Path(args.app).resolve()
    bin_dir = app / "Contents" / "Resources" / "bin"
    required = {
        "dimcode": bin_dir / "dimcode",
        "hiq-gateway": bin_dir / "hiq-gateway",
        "hiq-relay": bin_dir / "hiq-relay",
        "hiq-memory-mcp": bin_dir / "hiq-memory-mcp",
        "hiq-tools-mcp": bin_dir / "hiq-tools-mcp",
    }
    missing = [name for name, path in required.items() if not os.access(path, os.X_OK)]
    if missing:
        raise SystemExit(f"packaged binaries missing: {missing}")

    work = Path(args.work or tempfile.mkdtemp(prefix="hiq-relay-e2e."))
    home = work / "home"
    dim_root = work / "dimroot"
    dim_home = work / "dimhome"
    workspace = work / "ws"
    relay_data = work / "relay"
    for directory in (home, dim_root, dim_home, workspace, relay_data):
        directory.mkdir(parents=True, exist_ok=True)
    os.chmod(dim_root, 0o700)
    access = work / "access.json"
    access.write_text(json.dumps({"mode": "full-access"}) + "\n", encoding="utf-8")

    env = os.environ.copy()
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
            "HIQ_DIM_RPC_TIMEOUT_SECS": "600",
            "DIM_USER_AGENT": "hiq/relay-e2e",
        }
    )

    port = free_port()
    public_url = f"http://127.0.0.1:{port}"
    dim_log = (work / "dimcode.log").open("w")
    relay_log = (work / "relay.log").open("w")
    gateway_log = (work / "gateway.log").open("w")
    dim: subprocess.Popen | None = None
    relay: subprocess.Popen | None = None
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
                str(dim_home),
                "--unix",
                str(dim_root / "daemon.sock"),
                "--no-ws",
            ],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=dim_log,
            stderr=subprocess.STDOUT,
        )
        wait_unix_socket(dim_root / "daemon.sock", dim, 90)
        print("PASS isolated Dima app server")
        result["passes"].append("dimcode.app_server")

        relay = subprocess.Popen(
            [
                str(bin_dir / "hiq-relay"),
                "--listen",
                f"127.0.0.1:{port}",
                "--public-url",
                public_url,
                "--data",
                str(relay_data),
            ],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=relay_log,
            stderr=subprocess.STDOUT,
        )
        credential_match = wait_regex(
            work / "relay.log",
            re.compile(r'"credential"\s*:\s*"([0-9a-f]{64})"'),
            30,
        )
        owner_credential = credential_match.group(1)
        status, body, _ = http("GET", f"{public_url}/relay/info")
        if status != 200 or json.loads(body).get("relayId") is None:
            raise AssertionError(f"/relay/info: {status} {body[:500]}")
        if mode(relay_data / "store.json") != 0o600:
            raise AssertionError(
                f"relay store mode is {oct(mode(relay_data / 'store.json'))}"
            )
        print("PASS relay bootstrap credential and /relay/info")
        result["passes"].append("relay.bootstrap")

        config_path = home / "gateway" / "config.json"
        config_path.parent.mkdir(parents=True, exist_ok=True)
        config_path.write_text(
            json.dumps(
                {"relay": {"url": public_url, "credential": owner_credential}}
            ),
            encoding="utf-8",
        )
        os.chmod(config_path, 0o600)

        gateway = subprocess.Popen(
            [
                str(bin_dir / "hiq-gateway"),
                "--bind",
                "127.0.0.1",
                "--port",
                "0",
                "--cwd",
                str(workspace),
                "--dim-socket",
                str(dim_root / "daemon.sock"),
            ],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=gateway_log,
            stderr=subprocess.STDOUT,
        )
        relay_status_path = home / "gateway" / "relay-state.json"
        status = wait_json(
            relay_status_path,
            lambda value: value.get("connected") is True
            and bool(value.get("joinCode"))
            and value.get("url") == public_url,
            45,
        )
        if mode(relay_status_path) != 0o600:
            raise AssertionError(
                f"relay-state.json mode is {oct(mode(relay_status_path))}"
            )
        print("PASS desktop owner connects to self-hosted relay")
        result["passes"].append("relay.owner_connected")

        status, body, _ = http("GET", public_url + "/")
        if status != 200 or b"HIQ" not in body:
            raise AssertionError(f"relay PWA proxy failed: {status} {body[:500]!r}")
        print("PASS relay proxies the gateway PWA")
        result["passes"].append("relay.pwa_proxy")

        join_code = json.loads(
            relay_status_path.read_text(encoding="utf-8")
        )["joinCode"]
        response = http(
            "POST",
            public_url + "/relay/join",
            {
                "code": join_code,
                "deviceId": "phone-relay-e2e",
                "deviceName": "Relay E2E Phone",
                "platform": "ios",
                "appVersion": "pwa",
            },
        )
        join = json.loads(response[1])
        if response[0] != 200 or not join.get("requestId"):
            raise AssertionError(f"join submit failed: {response[0]} {join}")
        pending = wait_json(
            relay_status_path,
            lambda value: any(
                item.get("requestId") == join["requestId"]
                for item in value.get("pending", [])
            ),
            30,
        )
        request = next(
            item
            for item in pending["pending"]
            if item.get("requestId") == join["requestId"]
        )
        if request.get("verifyCode") != join.get("verifyCode"):
            raise AssertionError(
                f"desktop verify code differs: {request} vs {join}"
            )
        decision = control(
            home,
            {
                "action": "decide",
                "requestId": join["requestId"],
                "approve": True,
            },
        )
        if decision.get("value", {}).get("approve") is not True:
            raise AssertionError(f"unexpected decide response: {decision}")
        approved = None
        deadline = time.time() + 35
        while time.time() < deadline:
            status, body, _ = http(
                "GET",
                public_url
                + "/relay/join/"
                + join["requestId"]
                + "?token="
                + join["pollToken"],
            )
            body_json = json.loads(body)
            if body_json.get("status") == "approved":
                approved = body_json
                break
            if body_json.get("status") in {"rejected", "expired"}:
                raise AssertionError(f"join ended as {body_json}")
            time.sleep(0.5)
        if not approved or not approved.get("credential"):
            raise AssertionError("join did not return a member credential")
        member_credential = approved["credential"]
        print("PASS join code, desktop approval and member credential")
        result["passes"].append("relay.pairing")

        socket_url = public_url.replace("http://", "ws://").replace(
            "https://", "wss://"
        ) + "/mobile-ws"
        phone = await websockets.connect(
            socket_url,
            subprotocols=[f"hiq-relay.{member_credential}", "hiq-mobile"],
            max_size=8 * 1024 * 1024,
            open_timeout=15,
        )
        hello = json.loads(await asyncio.wait_for(phone.recv(), 15))
        if hello.get("type") != "hello":
            raise AssertionError(f"phone bridge missing hello: {hello}")
        await phone.send(json.dumps({"type": "session_list"}))
        listed = None
        deadline = time.time() + 30
        while time.time() < deadline:
            message = json.loads(
                await asyncio.wait_for(
                    phone.recv(), timeout=max(1, deadline - time.time())
                )
            )
            if message.get("type") == "session_list":
                listed = message
                break
        await phone.close()
        if listed is None or listed.get("result") is None:
            raise AssertionError("phone did not receive session_list through relay")
        print("PASS phone WebSocket reaches the real gateway session protocol")
        result["passes"].append("relay.mobile_ws")

        rejected = False
        try:
            bad = await websockets.connect(
                socket_url,
                subprotocols=["hiq-relay.invalid", "hiq-mobile"],
                open_timeout=10,
            )
            await bad.close()
        except Exception:
            rejected = True
        if not rejected:
            raise AssertionError("invalid relay credential opened a mobile socket")
        print("PASS invalid relay credential is rejected")
        result["passes"].append("relay.invalid_credential")

        result["ok"] = True
        (work / "relay-e2e-result.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        print(f"PASS relay E2E evidence={work}")
        return 0
    finally:
        relay_log.close()
        gateway_log.close()
        dim_log.close()
        for process in (gateway, relay, dim):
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
        print(f"FAIL relay E2E: {error}", file=sys.stderr)
        raise


if __name__ == "__main__":
    sys.exit(main())
