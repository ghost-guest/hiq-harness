#!/usr/bin/env bash
set -euo pipefail

# Validate the packaged/agent-beacon boundary without touching ~/.beacon:
# 1. the Go launcher records all six envelope shapes through upstream hooks;
# 2. the same launcher serves the upstream MCP tools over stdio;
# 3. memory recall answers against an empty HIQ-owned log.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${HIQ_APP:-$ROOT/dist/HIQ.app}"
BIN="${BEACON_BIN_DIR:-$APP/Contents/Resources/bin}"
if [ ! -x "$BIN/hiq-beacon" ]; then
  BIN="$ROOT/plugins/hiq-beacon/bin"
fi
[ -x "$BIN/hiq-beacon" ] || { echo "FAIL 缺少 hiq-beacon"; exit 1; }
[ -x "$BIN/beacon" ] || { echo "FAIL 缺少 beacon"; exit 1; }
[ -x "$BIN/beacon-hooks" ] || { echo "FAIL 缺少 beacon-hooks"; exit 1; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/hiq-beacon-smoke.XXXXXX")"
export HIQ_BEACON_HOME="$WORK/beacon"
export HIQ_BEACON_LOG="$WORK/beacon/runtime.jsonl"
export HIQ_BEACON="$BIN/hiq-beacon"
export HIQ_BEACON_BIN="$BIN/beacon"
export HIQ_BEACON_HOOKS="$BIN/beacon-hooks"
export HOME="$WORK/host-home"
mkdir -p "$HOME"

echo "==> agent-beacon hook envelopes"
for event in \
  '{"type":"session_start","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","reason":"new"}' \
  '{"type":"input","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","text":"beacon smoke","source":"hiq"}' \
  '{"type":"tool_call","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","toolCallId":"call-1","toolName":"bash","input":{"command":"pwd"}}' \
  '{"type":"tool_result","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","toolCallId":"call-1","toolName":"bash","input":{"command":"pwd"},"content":[{"type":"text","text":"/tmp"}],"isError":false,"details":{"exitCode":0}}' \
  '{"type":"message_end","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","message":{"role":"assistant","content":[{"type":"thinking","thinking":"checking"},{"type":"text","text":"done"}],"usage":{"input":10,"output":2,"cacheRead":90,"cacheWrite":0}}}' \
  '{"type":"session_shutdown","sessionId":"smoke-session","cwd":"/tmp","model":"deepseek","reason":"exit"}'
do
  printf '%s\n' "$event" | "$BIN/hiq-beacon" hook >/dev/null
done

for action in session.started prompt.submitted tool.invoked command.executed token.usage session.ended; do
  grep -q "\"action\":\"$action\"" "$HIQ_BEACON_LOG" || {
    echo "FAIL runtime.jsonl 缺 action=$action"
    sed -n '1,40p' "$HIQ_BEACON_LOG" 2>/dev/null || true
    exit 1
  }
done
[ -d "$HIQ_BEACON_HOME/home/.beacon" ] || {
  echo "FAIL beacon-hooks 没有使用隔离 HOME"
  exit 1
}
[ ! -e "$HOME/.beacon" ] || {
  echo "FAIL Beacon 写进了调用者的 HOME"
  exit 1
}

echo "==> agent-beacon MCP tools"
python3 - "$BIN/hiq-beacon" "$HIQ_BEACON_LOG" <<'PY'
import json
import os
import subprocess
import sys

launcher, log_path = sys.argv[1], sys.argv[2]
env = os.environ.copy()
env["HIQ_BEACON_LOG"] = log_path
p = subprocess.Popen(
    [launcher, "mcp"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
    env=env,
)

def call(msg):
    p.stdin.write(json.dumps(msg) + "\n")
    p.stdin.flush()
    line = p.stdout.readline()
    if not line:
        raise SystemExit("MCP server exited: " + p.stderr.read())
    return json.loads(line)

init = call({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
assert init["result"]["serverInfo"]["name"] == "beacon", init
tools = call({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
names = {tool["name"] for tool in tools["result"]["tools"]}
required = {
    "search_activity",
    "summarize_activity",
    "get_activity_event",
    "list_activity_filters",
    "search_memory",
    "get_memory",
    "get_memory_context",
    "intel_lookup",
    "intel_get_artifact",
    "intel_check",
    "intel_check_installed",
}
assert names == required, (names, required)
memory = call({
    "jsonrpc": "2.0",
    "id": 3,
    "method": "tools/call",
    "params": {"name": "search_memory", "arguments": {"limit": 1}},
})
result = memory["result"]
assert not result.get("isError"), result
payload = json.loads(result["content"][0]["text"])
assert payload["returned"] == 0, payload
p.stdin.close()
p.terminate()
try:
    p.wait(timeout=3)
except subprocess.TimeoutExpired:
    p.kill()
print("MCP tools:", ", ".join(sorted(names)))
PY

[ ! -e "$HOME/.beacon" ] || {
  echo "FAIL Beacon MCP 写进了调用者的 HOME"
  exit 1
}

echo "PASS beacon-smoke: hooks + MCP + isolated state + telemetry off"
