#!/usr/bin/env bash
# 真引擎验证「deferred 工具激活只改 tools 尾部」。
#
# 为什么需要它：`active_tool_list_from_catalog` 的单测只能证明函数排序，
# 证明不了 turn loop 真的把会话级激活顺序传给了出站请求。这里用一个本地
# mock 上游脚本化两次 `tool_search`（先 Web、再 Git），把引擎实际发出的
# `tools` 数组逐字节抓下来：
#
#   1. 第二次激活后，前一次的 tools 必须仍是后一次 tools 的字节前缀；
#   2. 尾部的名字顺序必须是激活顺序（Web, Git），不是目录顺序（Git, Web）。
#
# 依据：Reasonix `benchmarks/tool-surface-cache/README.md`——追加在尾部免费，
# 其余位置按「插入点之后全部作废」计费。
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${HARNESSD_BIN:?}" "${HARNESS_ENGINE_BIN:?}" "${CODEWHALE_HOME:?}"
export CODEWHALE_HOME
THREAD_BODY="${HARNESSD_THREAD_BODY-}"
[ -n "$THREAD_BODY" ] || THREAD_BODY='{"auto_approve":true,"model":"deepseek-v4.1-flash"}'

WORK=$(mktemp -d /tmp/tool-surface.XXXXXX)
MOCK_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
PROXY_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
ENGINE_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')

cleanup() {
  [ -n "${HP:-}" ] && kill "$HP" 2>/dev/null
  [ -n "${PP:-}" ] && kill "$PP" 2>/dev/null
  [ -n "${MP:-}" ] && kill "$MP" 2>/dev/null
  pkill -f "app-server --http.*--port $ENGINE_PORT" 2>/dev/null
  if [ "${KEEP_WS:-0}" = 1 ]; then echo "保留现场：$WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT

cat > "$WORK/mock.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, log_path = int(sys.argv[1]), sys.argv[2]
log = open(log_path, "w", encoding="utf-8")


def tool_result_count(messages):
    return sum(1 for message in messages if message.get("role") == "tool")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("content-length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        messages = body.get("messages") or []
        results = tool_result_count(messages)
        warm = int(body.get("max_tokens") or 0) <= 1
        log.write(json.dumps({
            "results": results,
            "warm": warm,
            "tools": body.get("tools") or [],
        }, ensure_ascii=False) + "\n")
        log.flush()

        if warm:
            chunks = [{
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 16, "completion_tokens": 1, "total_tokens": 17,
                          "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 16},
            }]
        elif results == 0:
            chunks = [{
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{
                    "index": 0, "id": "call_web", "type": "function",
                    "function": {"name": "tool_search", "arguments": json.dumps({"query": "^web$", "match": "regex"})},
                }]}, "finish_reason": None}],
            }, {
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
                "usage": {"prompt_tokens": 9000, "completion_tokens": 20, "total_tokens": 9020,
                          "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 9000},
            }]
        elif results == 1:
            chunks = [{
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{
                    "index": 0, "id": "call_git", "type": "function",
                    "function": {"name": "tool_search", "arguments": json.dumps({"query": "^git$", "match": "regex"})},
                }]}, "finish_reason": None}],
            }, {
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
                "usage": {"prompt_tokens": 9200, "completion_tokens": 20, "total_tokens": 9220,
                          "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 9200},
            }]
        else:
            chunks = [{
                "id": "mock", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": "DONE"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 9400, "completion_tokens": 2, "total_tokens": 9402,
                          "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 9400},
            }]

        payload = b"".join(b"data: " + json.dumps(c).encode() + b"\n\n" for c in chunks)
        payload += b"data: [DONE]\n\n"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_args):
        pass


ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY
python3 "$WORK/mock.py" "$MOCK_PORT" "$WORK/requests.jsonl" &
MP=$!
disown "$MP" 2>/dev/null || true

if [ -x "$ROOT/target/debug/hiq-proxy" ]; then
  "$ROOT/target/debug/hiq-proxy" --listen "127.0.0.1:$PROXY_PORT" \
    --upstream "http://127.0.0.1:$MOCK_PORT/v1" --user-agent hiq/0.1.0 \
    >"$WORK/proxy.log" 2>&1 &
  PP=$!
  BASE="http://127.0.0.1:$PROXY_PORT"
else
  BASE="http://127.0.0.1:$MOCK_PORT"
fi

CODEWHALE_BASE_URL="$BASE" "$HARNESS_ENGINE_BIN" app-server --http --insecure-no-auth \
  --port "$ENGINE_PORT" >"$WORK/engine.log" 2>&1 &
up=0
for _ in $(seq 1 40); do
  curl -sf -m 1 "http://127.0.0.1:$ENGINE_PORT/healthz" >/dev/null && { up=1; break; }
  sleep 0.5
done
[ "$up" = 1 ] || { echo "FAIL 引擎没起来"; tail -20 "$WORK/engine.log"; exit 1; }

FIFO="$WORK/in.fifo"
mkfifo "$FIFO"
( cd "$WORK" && HARNESSD_THREAD_BODY="$THREAD_BODY" CODEWHALE_BASE_URL="$BASE" \
    exec "$HARNESSD_BIN" serve --compat orbit --http-engine "http://127.0.0.1:$ENGINE_PORT" \
      --log ./timebus.ndjson < "$FIFO" > "$WORK/harnessd.log" 2>&1 ) &
HP=$!
exec 9>"$FIFO"

python3 -c 'import json,sys;print(json.dumps({"id":"s1","type":"prompt","message":"请先加载 Web 工具，再加载 Git 工具，然后结束。"}))' >&9

ended=0
for _ in $(seq 1 240); do
  [ "$(grep -c '"kind":"turn.end"' "$WORK/timebus.ndjson" 2>/dev/null || true)" -ge 1 ] && { ended=1; break; }
  sleep 0.5
done
exec 9>&-
sleep 1
kill "$HP" 2>/dev/null; wait "$HP" 2>/dev/null || true
HP=
[ "$ended" = 1 ] || { echo "FAIL 回合没闭合"; tail -20 "$WORK/timebus.ndjson"; exit 1; }

python3 - "$WORK/requests.jsonl" <<'PY'
import json, os, sys

rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    try:
        rows.append(json.loads(line))
    except json.JSONDecodeError:
        continue

# Keep the last non-warm request per tool-result count: retries must not hide
# the surface that actually ran.
seen = {}
for row in rows:
    if row["warm"]:
        continue
    seen[row["results"]] = row

def encoded(tools):
    return json.dumps(tools, ensure_ascii=False, separators=(",", ":"))

def names(tools):
    return [tool.get("name") or (tool.get("function") or {}).get("name") for tool in tools]

problems = []
for count in (0, 1, 2):
    if count not in seen:
        problems.append(f"没有抓到 tool_result={count} 的请求")

if not problems:
    frozen = os.environ.get("HIQ_TOOL_SURFACE", "") in ("frozen", "1", "true")
    base = encoded(seen[0]["tools"])
    one = encoded(seen[1]["tools"])
    two = encoded(seen[2]["tools"])
    print("工具面名字（激活前）:", names(seen[0]["tools"]))
    print("工具面名字（+Web）  :", names(seen[1]["tools"]))
    print("工具面名字（+Git）  :", names(seen[2]["tools"]))
    added_one = [name for name in names(seen[1]["tools"]) if name not in names(seen[0]["tools"])]
    added_two = [name for name in names(seen[2]["tools"]) if name not in names(seen[1]["tools"])]
    print("新增（第 1 次）:", added_one)
    print("新增（第 2 次）:", added_two)
    if frozen:
        # Session-frozen surface: nothing may change at all, and the deferred
        # tools are already advertised so `tool_search` never has to grow the
        # block mid-conversation (Dim `tool_binding.rs:5-8`).
        if not (base == one == two):
            problems.append("冻结模式下 tools 段在会话中变了")
        for name in ("Web", "Git"):
            if name not in names(seen[0]["tools"]):
                problems.append(f"冻结模式下 {name} 未在首请求出现")
    else:
        if added_one != ["Web"]:
            problems.append(f"第一次应只激活 Web，实际 {added_one}")
        if added_two != ["Git"]:
            problems.append(f"第二次应只激活 Git，实际 {added_two}")
        if not one.startswith(base[:-1]):
            problems.append("激活 Web 后 tools 不再是激活前 tools 的字节前缀")
        if not two.startswith(one[:-1]):
            problems.append("激活 Git 后 tools 不再是激活 Web 后 tools 的字节前缀（中间插入了）")
        if names(seen[2]["tools"])[-2:] != ["Web", "Git"]:
            problems.append(f"尾部顺序不是激活顺序：{names(seen[2]['tools'])[-2:]}")

if problems:
    print("FAIL " + "；".join(problems))
    sys.exit(1)
print("PASS 工具面整场稳定（冻结=字节相等；deferred=只追加尾部）")
PY
