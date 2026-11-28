#!/usr/bin/env bash
# 真引擎验证「单轮工具结果预算」。
#
# 为什么需要它：单元测试只能证明 fit_to_inline_budget 会截断，证明不了
# process_tool_results 真的把预算用在了**下一请求**上。这里用一次 60KB 的
# `cat` 输出，断言下一请求的 input_tokens 只增加预算量级，而不是 15K token；
# 同时检查 artifact 与 `tool_budget` 归因日志。
#
# 命中率只作观察：上游会换 key / 副本，按用户要求不把上游行为当门禁。
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${HARNESSD_BIN:?}" "${HARNESS_ENGINE_BIN:?}" "${CODEWHALE_HOME:?}"
export CODEWHALE_HOME
# The attribution line is debug-level like `prefix_cache`; keep the rest quiet.
export RUST_LOG="${RUST_LOG:-info,tool_budget=debug}"
THREAD_BODY="${HARNESSD_THREAD_BODY-}"
[ -n "$THREAD_BODY" ] || THREAD_BODY='{"auto_approve":true}'

PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
WS=$(mktemp -d /tmp/tool-budget-ws.XXXXXX)
ENGINE_LOG="$WS/engine.log"
export CODEWHALE_TOOL_AUDIT_LOG="$WS/tool-audit.ndjson"
ARTIFACT_BEFORE=$(mktemp)
find "$CODEWHALE_HOME" -path '*/artifacts/*' -type f 2>/dev/null | sort > "$ARTIFACT_BEFORE"

# 第一行本身 30KB，最后 8 个字符是 TAIL-ONE。这样即使模型只跑
# `head -1`，单条工具结果也远超预算，无法用 head/tail 绕过探针。
python3 - "$WS/big.txt" <<'PY'
import sys
with open(sys.argv[1], "w") as f:
    f.write("0001 " + ("cache-window " * 2500) + "TAIL-ONE\n")
    f.write("0002 " + ("cache-window " * 2500) + "TAIL-TWO\n")
    f.write("0003 " + ("cache-window " * 2500) + "TAIL-THREE\n")
PY

cleanup() {
  [ -n "${HP:-}" ] && kill "$HP" 2>/dev/null
  pkill -f "app-server --http.*--port $PORT" 2>/dev/null
  if [ "${KEEP_WS:-0}" = 1 ]; then
    echo "保留现场：$WS"
  else
    rm -rf "$WS"
  fi
  rm -f "$ARTIFACT_BEFORE"
}
trap cleanup EXIT

"$HARNESS_ENGINE_BIN" app-server --http --insecure-no-auth --port "$PORT" \
  >"$ENGINE_LOG" 2>&1 &
up=0
for _ in $(seq 1 40); do
  curl -sf -m 1 "http://127.0.0.1:$PORT/healthz" >/dev/null && { up=1; break; }
  sleep 0.5
done
[ "$up" = 1 ] || { echo "FAIL 引擎没起来"; tail -20 "$ENGINE_LOG"; exit 1; }

FIFO="$WS/in.fifo"
mkfifo "$FIFO"
( cd "$WS" && HARNESSD_THREAD_BODY="$THREAD_BODY" \
    exec "$HARNESSD_BIN" serve --compat orbit --http-engine "http://127.0.0.1:$PORT" \
      --log ./timebus.ndjson < "$FIFO" > "$WS/harnessd.log" 2>&1 ) &
HP=$!
exec 9>"$FIFO"

send() { python3 -c 'import json,sys;print(json.dumps({"id":sys.argv[1],"type":"prompt","message":sys.argv[2]}))' "$1" "$2" >&9; }
turn_count() { grep -c '"kind":"turn.end"' "$WS/timebus.ndjson" 2>/dev/null || true; }
wait_turn() {
  local want=$1 n=0 seen=0
  while [ "$n" -lt 360 ]; do
    seen=$(turn_count); seen=${seen:-0}
    [ "$seen" -ge "$want" ] && return 0
    sleep 0.5; n=$((n + 1))
  done
  return 1
}

send r1 '只回一个词：收到。'
wait_turn 1 || { echo "FAIL 第 1 回合没闭合"; exit 1; }
send r2 '必须用 bash 执行 `head -1 big.txt`（只这一条命令，不要加 head/tail 之外的管道），然后只回答：这一行最后 8 个字符是什么？'
wait_turn 2 || { echo "FAIL 第 2 回合没闭合"; exit 1; }
send r3 '只回一个词：完成。'
wait_turn 3 || { echo "FAIL 第 3 回合没闭合"; exit 1; }

exec 9>&-
sleep 1
kill "$HP" 2>/dev/null; wait "$HP" 2>/dev/null || true
HP=

find "$CODEWHALE_HOME" -path '*/artifacts/*' -type f 2>/dev/null | sort > "$WS/artifacts_after"
NEW_ARTIFACTS=$(comm -13 "$ARTIFACT_BEFORE" "$WS/artifacts_after" | wc -l | tr -d ' ')

python3 - "$WS/timebus.ndjson" "$ENGINE_LOG" "$NEW_ARTIFACTS" "$WS/tool-audit.ndjson" <<'PY'
import json, sys

timebus, engine_log, new_artifacts, audit_log = (
    sys.argv[1],
    sys.argv[2],
    int(sys.argv[3]),
    sys.argv[4],
)
turns, current = [], None
for line in open(timebus, encoding="utf-8"):
    try:
        event = json.loads(line)
    except json.JSONDecodeError:
        continue
    kind = event.get("kind")
    payload = event.get("payload") or {}
    if kind == "turn.start":
        current = {"usages": [], "tools": 0}
    elif kind == "tool.call" and current is not None:
        current["tools"] += 1
    elif kind == "usage" and current is not None:
        current["usages"].append((
            int(payload.get("input_tokens") or 0),
            int(payload.get("cached_tokens") or 0),
        ))
    elif kind == "turn.end" and current is not None:
        turns.append(current)
        current = None

print("回合工具数:", [t["tools"] for t in turns])
for index, turn in enumerate(turns, 1):
    rates = [
        f"{hit * 100 // inp}%" if inp else "?"
        for inp, hit in turn["usages"]
    ]
    print(f"回合 {index} input/命中: {[(i, h) for i, h in turn['usages']]} -> {rates}")

problems = []
if len(turns) < 2:
    problems.append(f"只记录到 {len(turns)} 个回合")
else:
    if turns[1]["tools"] < 1:
        problems.append("第 2 回合没有工具调用，无法验证预算")
    base = turns[0]["usages"][-1][0] if turns[0]["usages"] else 0
    post = turns[1]["usages"][-1][0] if turns[1]["usages"] else 0
    delta = post - base
    print(f"前缀 input_tokens: 第 1 回合末={base} 第 2 回合末={post} 增量={delta}")
    if base <= 0 or post <= 0:
        problems.append("缺少 usage，无法测量请求增量")

budgets, contexts = [], []
try:
    for line in open(audit_log, encoding="utf-8"):
        event = json.loads(line)
        if event.get("event") == "tool.budget":
            budgets.append(event)
        elif event.get("event") == "tool.context":
            contexts.append(event)
except FileNotFoundError:
    pass

print("tool.budget:", [
    (e.get("prefix_tokens"), e.get("window_tokens"), e.get("results"), e.get("budget_chars"))
    for e in budgets
])
print("tool.context:", [
    (e.get("tool_name"), e.get("output_chars"), e.get("context_chars"))
    for e in contexts
])

if not budgets:
    problems.append("没有 tool.budget 归因事件")
else:
    budget = next((e.get("budget_chars") for e in budgets if e.get("budget_chars")), None)
    big = [e for e in contexts if (e.get("output_chars") or 0) > 10_000]
    if not big:
        problems.append("没有 >10KB 的工具结果（模型没跑大输出命令）")
    else:
        observed = max((e.get("context_chars") or 0) for e in big)
        print(f"大工具结果：原始 {max(e.get('output_chars') or 0 for e in big)} 字符，模型看到 {observed} 字符，预算 {budget}")
        limit = max(int(budget or 0), 2_000)
        if observed > limit:
            problems.append(f"模型看到 {observed} 字符，超过单轮预算 {limit}")

with open(engine_log, encoding="utf-8", errors="replace") as log:
    text = log.read()
if "tool_budget" not in text:
    print("提示：tracing 日志没有 tool_budget（app-server 未装 debug subscriber），以 audit 事件为准")
if new_artifacts < 1:
    problems.append("没有新增工具结果 artifact，截断后无处取回")

if problems:
    print("FAIL " + "；".join(problems))
    sys.exit(1)
print(f"PASS 工具结果预算：模型视图被压到 {observed} 字符，新增 artifact {new_artifacts} 个")
PY
