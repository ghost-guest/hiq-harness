#!/usr/bin/env bash
# 真上游缓存实测：在真实模型上跑一轮多步任务，逐请求核对
#   (1) tools 段是否整场不变（会话级工具面冻结）；
#   (2) deepseek 兼容中转是否只保留 reasoning_content 的「在场」而不再回放 CoT；
#   (3) 命中率（Magpie usage.jsonl 的 in / cache_read）。
#
# 用法（需要本机 Magpie 在 127.0.0.1:3425）：
#   HARNESSD_BIN=target/debug/harnessd \
#   HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
#   bash scripts/probe-cache-real.sh
#
# 依据：Dim `tool_binding.rs:5-8`（分支启动即冻结工具集）、
# `docs/adr/016-model-request-log.md`（99.6% 前缀命中）；Reasonix
# `benchmarks/tool-surface-cache`（只有尾部追加免费，其余按插入点计费）。
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${HARNESSD_BIN:?}" "${HARNESS_ENGINE_BIN:?}"
UPSTREAM="${MAGPIE_URL:-http://127.0.0.1:3425}"
USAGE="${MAGPIE_USAGE:-$HOME/.config/magpie/usage.jsonl}"
TASK_PROMPT="${TASK_PROMPT:-先读 README.md（只读前 80 行）和 Cargo.toml，再用三句话说明这个仓库做什么。不要修改任何文件。}"

WORK="$(mktemp -d /tmp/hiq-cache-real.XXXXXX)"
HOME_DIR="$WORK/home"
PROBE_DIR="$WORK/requests"
REPO="$WORK/repo"
mkdir -p "$HOME_DIR" "$PROBE_DIR"

PROXY_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
UP_HOST=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.urlparse(sys.argv[1]).hostname)' "$UPSTREAM")
UP_PORT=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.urlparse(sys.argv[1]).port or 80)' "$UPSTREAM")
cat > "$WORK/proxy.py" <<'PY'
import os, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import http.client

up_host, up_port, outdir = sys.argv[1], int(sys.argv[2]), sys.argv[3]
os.makedirs(outdir, exist_ok=True)
counter = {"n": 0}

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(length)
        counter["n"] += 1
        n = counter["n"]
        with open(os.path.join(outdir, f"req-{n:03d}.json"), "wb") as handle:
            handle.write(body)
        headers = {k: v for k, v in self.headers.items()
                   if k.lower() not in ("host", "content-length", "accept-encoding")}
        headers["content-length"] = str(len(body))
        conn = http.client.HTTPConnection(up_host, up_port, timeout=600)
        conn.request("POST", self.path, body=body, headers=headers)
        response = conn.getresponse()
        self.send_response(response.status)
        for name, value in response.getheaders():
            if name.lower() in ("transfer-encoding", "content-length", "connection"):
                continue
            self.send_header(name, value)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        while True:
            chunk = response.read(4096)
            if not chunk:
                break
            self.wfile.write(b"%x\r\n" % len(chunk) + chunk + b"\r\n")
            self.wfile.flush()
        self.wfile.write(b"0\r\n\r\n")
        self.wfile.flush()
        conn.close()

ThreadingHTTPServer(("127.0.0.1", int(sys.argv[4])), Handler).serve_forever()
PY
python3 "$WORK/proxy.py" "$UP_HOST" "$UP_PORT" "$PROBE_DIR" "$PROXY_PORT" &
PROXY_PID=$!
cleanup() {
  kill "$PROXY_PID" 2>/dev/null
  if [ "${KEEP_WS:-0}" = 1 ]; then echo "保留现场：$WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT

sleep 0.5
cat > "$HOME_DIR/config.toml" <<TOML
route_preferences_version = 1
provider = "magpipe"

[providers.magpipe]
kind = "openai-compatible"
model = "auto/deepseek-v4.1-flash"
api_key = "local-proxy"
base_url = "http://127.0.0.1:${PROXY_PORT}/v1"
# DeepSeek V4.1 Flash declares 1,000,000 input tokens in the bundled catalog
# (crates/config/assets/catalog_corrections.json). Codex's own traffic on this
# route reaches 271K, so the old 256K ceiling made the harness compact while
# the model still had three quarters of its window free. The probe uses the
# declared window so it measures the same prefix the desktop can keep.
context_window = 1000000
TOML

git clone -q --local "$ROOT" "$REPO"
BEFORE=0
[ -f "$USAGE" ] && BEFORE=$(wc -l < "$USAGE" | tr -d ' ')

( cd "$REPO" && \
  env HARNESS_THREAD_BODY='{"auto_approve":true,"model_provider_id":"magpipe","model":"auto/deepseek-v4.1-flash"}' \
      TASK_PROMPT="$TASK_PROMPT" \
      HARNESS_PROVIDER=magpipe \
      HARNESSD_BIN="$HARNESSD_BIN" \
      HARNESS_ENGINE_BIN="$HARNESS_ENGINE_BIN" \
      CODEWHALE_HOME="$HOME_DIR" \
      HIQ_TOOL_SURFACE="${HIQ_TOOL_SURFACE:-frozen}" \
      bash "$ROOT/scripts/bench-solve.sh" ) || { echo "FAIL bench-solve 未正常结束"; exit 1; }

python3 - "$PROBE_DIR" "$USAGE" "$BEFORE" "$REPO/.harness/timebus.ndjson" <<'PY'
import json, os, sys

probe_dir, usage_path, before, timebus_path = (
    sys.argv[1],
    sys.argv[2],
    int(sys.argv[3]),
    sys.argv[4],
)
thread = None
if os.path.exists(timebus_path):
    import re

    ids = set()
    for line in open(timebus_path, encoding="utf-8"):
        for match in re.findall(r"thr_[0-9a-f]{32}", line):
            ids.add(match)
    if len(ids) == 1:
        thread = ids.pop()
    elif ids:
        thread = sorted(ids)[-1]
bodies = []
for name in sorted(os.listdir(probe_dir)):
    if name.startswith("req-"):
        bodies.append(json.load(open(os.path.join(probe_dir, name))))

rows = []
if os.path.exists(usage_path):
    for line in open(usage_path):
        try:
            row = json.loads(line)
        except Exception:
            continue
        rows.append(row)
rows = rows[before:]

print(f"请求数: {len(bodies)}   usage 新增行: {len(rows)}")
tools_sizes, reasoning_replays = [], []
for index, body in enumerate(bodies, 1):
    tools = json.dumps(body.get("tools") or [], ensure_ascii=False)
    tools_sizes.append(len(tools))
    replayed = sum(
        len(message.get("reasoning_content") or "")
        for message in body.get("messages") or []
        if message.get("role") == "assistant"
    )
    reasoning_replays.append(replayed)
    print(f"  req#{index}: tools={len(tools):>6}B  replayed_reasoning_chars={replayed}")

usage_rows = [
    r
    for r in rows
    if r.get("in") is not None and (thread is None or r.get("session") == thread)
]
if usage_rows:
    print(f"\n上游用量（in=未命中, cache_read=命中；session={thread or '未识别'}）")
    total_in = total_hit = 0
    for r in usage_rows:
        miss, hit = r.get("in", 0), r.get("cache_read", 0)
        total_in += miss
        total_hit += hit
        rate = 100.0 * hit / max(miss + hit, 1)
        print(f"  {r.get('t','')[11:19]} in={miss:>6} cached={hit:>6} rate={rate:6.2f}% "
              f"out={r.get('out',0):>4} tools={r.get('up_parts',{}).get('tools')}")
    print(f"\n会话累计: miss={total_in} hit={total_hit} "
          f"平均命中={100.0*total_hit/max(total_in+total_hit,1):.2f}%")
    tail = [r for r in usage_rows[1:]]
    if tail:
        steady_miss = sum(r.get("in", 0) for r in tail)
        steady_hit = sum(r.get("cache_read", 0) for r in tail)
        print(f"去掉首请求: 平均命中={100.0*steady_hit/max(steady_miss+steady_hit,1):.2f}%")

failures = []
if len(set(tools_sizes)) > 1:
    failures.append(f"tools 段在会话中变了: {sorted(set(tools_sizes))}")
if any(reasoning_replays):
    failures.append(f"仍有 CoT 被回放: {reasoning_replays}")
if failures:
    print("\nFAIL " + "；".join(failures))
    sys.exit(1)
print("\nPASS 工具面整场不变；DeepSeek 兼容中转只保留字段在场，不回放思维链")
PY

# 逐请求归因：前缀是否只追加、新增消息按 role 的 token 数。
# 方法移植自 Reasonix `internal/runtime/agent/cache_shape.go`（BodyChain /
# compareBody）：前缀被改写和「只是长了尾巴」必须能分开报。
python3 "$ROOT/scripts/cache-attribution.py" "$PROBE_DIR"
