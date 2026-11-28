#!/usr/bin/env bash
# 让真实内核解一道 bench 题：引擎 ← harnessd ← orbit 方言。
# bench/run.py 在任务目录里以 cwd 调用，题目在 $TASK_PROMPT。
#
# 环境：HARNESSD_BIN、HARNESS_ENGINE_BIN(codewhale)、CODEWHALE_HOME、HARNESS_PROVIDER(默认 ollama)
set -uo pipefail
: "${HARNESSD_BIN:?}" "${HARNESS_ENGINE_BIN:?}" "${CODEWHALE_HOME:?}"
PROVIDER="${HARNESS_PROVIDER:-ollama}"
WAIT="${HARNESS_TURN_WAIT:-200}"
# 自定义路由（如本机 magipe 代理）要带 model_provider_id，靠这个变量传。
BODY="${HARNESS_THREAD_BODY:-}"
# 默认**不**让引擎自己批：auto_approve:true 会让引擎内部直接放行，
# 审批请求根本不会发给我们，插件和守卫等于被拔掉。实测过：同一个
# `git reset --hard` 在 true 下畅通无阻、在 false 下被 guard-safety 拦下。
[ -z "$BODY" ] && BODY='{"auto_approve":false}'

# 可选：挂一个插件（例如守卫），用来验证"真引擎下也真的拦"。
PLUGIN_ARGS=()
if [ -n "${HARNESS_PLUGIN:-}" ]; then PLUGIN_ARGS=(--plugin "$HARNESS_PLUGIN"); fi

PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
export CODEWHALE_HOME
# 自动预热默认关闭（它是库的显式开关，测试不该多发一次请求）；真上游
# 探针要量「首请求是否已命中」，所以这里默认打开。
# 每轮预热：工轮之后 body 长了，重放一次同体请求把这一轮的增量写进上游
# 前缀缓存，正式请求即整段命中。来源见 docs/HANDOFF.md「缓存 V9」。
HIQ_CACHE_PREWARM="${HIQ_CACHE_PREWARM:-on}" \
  HIQ_CACHE_PRIME_TURNS="${HIQ_CACHE_PRIME_TURNS:-on}" \
  "$HARNESS_ENGINE_BIN" app-server --http --insecure-no-auth --port "$PORT" >/tmp/bench-engine.log 2>&1 &
SRV=$!
trap 'kill $SRV 2>/dev/null' EXIT

for _ in $(seq 1 40); do
  curl -sf -m 1 "http://127.0.0.1:$PORT/healthz" >/dev/null && break
  sleep 0.5
done
curl -sf -m 5 -X POST "http://127.0.0.1:$PORT/v1/providers/$PROVIDER/switch" \
  -H 'content-type: application/json' -d '{}' >/dev/null || true

TID=$(curl -sf -m 10 -X POST "http://127.0.0.1:$PORT/v1/threads" -H 'content-type: application/json' \
  -d "$BODY" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("id",""))' 2>/dev/null)
[ -z "$TID" ] && exit 1

mkdir -p .harness
JSON=$(python3 - "$TASK_PROMPT" <<'PY'
import json, sys
print(json.dumps({"id": "1", "type": "prompt", "message": sys.argv[1]}))
PY
)

# harnessd 会一直泵到引擎的终态事件（turn_end / turn.failed）才返回，
# 所以这里不需要自己判定结束。
printf '%s\n' "$JSON" | HARNESSD_THREAD_BODY="$BODY" \
  "$HARNESSD_BIN" serve --compat orbit --http-engine "http://127.0.0.1:$PORT" \
    ${PLUGIN_ARGS[@]+"${PLUGIN_ARGS[@]}"} \
    --log ./.harness/timebus.ndjson >/tmp/bench-harnessd.log 2>&1
exit 0
