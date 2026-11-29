#!/usr/bin/env bash
# Rebuild, verify, install and relaunch HIQ from this checkout.
#
# The gate is intentionally end-to-end: unit tests, an assembled release app,
# and the packaged-runtime E2E (Dima daemon, plugins, real model, browser,
# memory and an external agent). A failed gate leaves the installed app alone.
#
# Usage:
#   bash scripts/self-update.sh
#   PROFILE=debug bash scripts/self-update.sh
#   bash scripts/self-update.sh --no-relaunch
#
# This script only manages HIQ.app. It never signals the user's separate
# dist/Dima.app or its daemon.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
PROFILE="${PROFILE:-release}"
APPS_DIR="${HIQ_APPS_DIR:-$HOME/Applications}"
APP="$APPS_DIR/HIQ.app"
STAGE="$APPS_DIR/HIQ.app.new"
BACKUP="$APPS_DIR/HIQ.app.bak"
BUILT="$ROOT/dist/HIQ.app"
RELAUNCH=1

for arg in "$@"; do
  case "$arg" in
    --no-relaunch) RELAUNCH=0 ;;
    *) echo "未知参数：$arg"; exit 2 ;;
  esac
done

step() { printf '\n== %s ==\n' "$1"; }

[ -d "$ROOT/.git" ] || { echo "FAIL 不是仓库：$ROOT"; exit 1; }
mkdir -p "$APPS_DIR"

step "1/6 Rust capability crates"
cargo test -q \
  -p hiq-capabilities \
  -p orbit-dim-bridge \
  -p hiq-gateway \
  -p hiq-relay \
  -p hiq-external-runner \
  -p hiq-tools-mcp \
  -p hiq-memory-mcp \
  -p hiq-xerj \
  -p hiq-rtk-shell

step "2/6 Orbit desktop tests"
( cd "$ROOT/apps/orbit" && cargo test -q -p orbit-pi --bin orbit-pi )

step "3/6 fetch RTK OSS and build official Rust/Go plugins"
bash "$ROOT/scripts/fetch-rtk.sh"
bash "$ROOT/scripts/fetch-beacon.sh"
bash "$ROOT/scripts/build-plugins.sh"

step "4/6 build release HIQ.app"
PROFILE="$PROFILE" bash "$ROOT/scripts/bundle-macos.sh"
[ -x "$BUILT/Contents/Resources/bin/dima-bridge" ] || {
  echo "FAIL 打包后缺少 dima-bridge"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/hiq-relay" ] || {
  echo "FAIL 打包后缺少 hiq-relay"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/hiq-shell/bash" ] || {
  echo "FAIL 打包后缺少 RTK shell wrapper"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/rtk" ] || {
  echo "FAIL 打包后缺少 rtk-oss"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/hiq-beacon" ] || {
  echo "FAIL 打包后缺少 hiq-beacon"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/beacon" ] || {
  echo "FAIL 打包后缺少 beacon"
  exit 1
}
[ -x "$BUILT/Contents/Resources/bin/beacon-hooks" ] || {
  echo "FAIL 打包后缺少 beacon-hooks"
  exit 1
}

step "5/6 packaged runtime E2E"
HIQ_APP="$BUILT" bash "$ROOT/scripts/beacon-smoke.sh"
HIQ_APP="$BUILT" SKIP_BUILD=1 \
  HIQ_E2E_AGENTS="${HIQ_E2E_AGENTS:-codex}" \
  HIQ_E2E_GATEWAY=1 \
  bash "$ROOT/scripts/smoke-app.sh"
HIQ_APP="$BUILT" python3 "$ROOT/scripts/beacon-e2e.py"

step "6/6 atomic install and relaunch"
rm -rf "$STAGE"
ditto "$BUILT" "$STAGE"
if [ -d "$APP" ]; then
  rm -rf "$BACKUP"
  mv "$APP" "$BACKUP"
fi
mv "$STAGE" "$APP"

# The app may be running from dist/ or from the installed path. Quit only HIQ
# UI/bridge processes; leave HIQ's dimcode daemon alive so an idle session can
# be reused and the user's unrelated Dima app is never touched.
for pattern in \
  "$ROOT/dist/HIQ.app/Contents/MacOS/HIQApp" \
  "$APP/Contents/MacOS/HIQApp" \
  "$ROOT/dist/HIQ.app/Contents/Resources/bin/dima-bridge" \
  "$APP/Contents/Resources/bin/dima-bridge" \
  "$ROOT/dist/HIQ.app/Contents/Resources/bin/hiq-proxy" \
  "$APP/Contents/Resources/bin/hiq-proxy"; do
  pkill -f "$pattern" 2>/dev/null || true
done

# A self-update must also replace HIQ's own Dima daemon. The daemon reads the
# model config once at startup; leaving the old one alive makes the new bridge
# keep the old direct upstream (and therefore no cache proxy). Only processes
# carrying HIQ's socket path are touched; the user's separate Dima.app daemon
# has a different socket and is never signaled.
HIQ_SOCKET="$HOME/Library/Application Support/HIQ/dima/daemon.sock"
if pgrep -f "$HIQ_SOCKET" >/dev/null 2>&1; then
  echo "停止旧 HIQ daemon 以加载新的缓存代理配置…"
  pkill -TERM -f "$HIQ_SOCKET" 2>/dev/null || true
  for _ in $(seq 1 50); do
    pgrep -f "$HIQ_SOCKET" >/dev/null 2>&1 || break
    sleep 0.2
  done
  if pgrep -f "$HIQ_SOCKET" >/dev/null 2>&1; then
    echo "旧 HIQ daemon 未在 10 秒内退出，发送 KILL…"
    pkill -KILL -f "$HIQ_SOCKET" 2>/dev/null || true
    sleep 1
  fi
fi

echo "已安装：$APP"
echo "旧版备份：$BACKUP"

if [ "$RELAUNCH" = 1 ]; then
  sleep 1
  open -n "$APP"
  echo "已启动：$APP"
fi

echo
echo "PASS self-update：tests + release bundle + packaged E2E + install/relaunch"
