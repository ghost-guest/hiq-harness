#!/usr/bin/env bash
# 同一 CODEWHALE_HOME 只允许一个 runtime owner。
#
# 实测：旧 owner 还在时，新起的 app-server 会把模型调用路由给旧 daemon，
# 于是 `CODEWHALE_BASE_URL`（hiq-proxy）被绕过 —— 回合照样能跑，但
# `/__hiq/health` 的 requests 是 0，出站 UA 又变回引擎硬编码的 Mozilla。
# 这个失败是静默的，只有数代理请求数才看得出来。

stop_stale_engine_owner() {
  local home="$1"
  local receipt="$home/run/daemon.sock.owner.json"
  [ -f "$receipt" ] || return 0

  local pid
  pid="$(sed -n 's/.*"pid"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$receipt" | head -1)"
  [ -n "$pid" ] || return 0
  kill -0 "$pid" 2>/dev/null || return 0

  local cmd
  cmd="$(ps -p "$pid" -o command= 2>/dev/null || true)"
  case "$cmd" in
    *codewhale*app-server*)
      # macOS 自带 bash 3.2 在 UTF-8 locale 下会把全角右括号当成变量名
      # 的一部分：`$pid）` 被解析成变量 `pid）`，`set -u` 直接报
      # `pid�: unbound variable`。必须用 `${pid}` 显式收尾。
      echo "停止残留引擎 runtime owner（PID ${pid}）…"
      kill "$pid" 2>/dev/null || true
      ;;
    *)
      echo "runtime owner 被非引擎进程占用（PID ${pid}）：$cmd" >&2
      return 1
      ;;
  esac

  local _
  for _ in $(seq 1 20); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.25
  done
  kill -9 "$pid" 2>/dev/null || true
  return 0
}
