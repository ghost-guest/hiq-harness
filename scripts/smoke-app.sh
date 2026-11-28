#!/usr/bin/env bash
# Packaged-app acceptance for the HIQ + Dima architecture.
#
# This deliberately runs the binaries inside HIQ.app, not the build tree. It
# starts an isolated Dima daemon and exercises the packaged bridge, both plugin
# runtimes, a real model turn, memory, personas, browser MCP, Computer Use
# status and at least one external coding agent.
#
# Usage:
#   bash scripts/smoke-app.sh
#   SKIP_BUILD=1 bash scripts/smoke-app.sh
#   HIQ_E2E_AGENTS=codex,claude,pi bash scripts/smoke-app.sh

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${HIQ_APP:-$ROOT/dist/HIQ.app}"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  echo "==> build official Rust/Go plugins"
  bash "$ROOT/scripts/build-plugins.sh"
  echo "==> build HIQ.app"
  ( cd "$ROOT" && PROFILE="${PROFILE:-release}" bash scripts/bundle-macos.sh )
fi

[ -x "$APP/Contents/Resources/bin/dima-bridge" ] || {
  echo "FAIL 缺少打包 bridge：$APP"
  exit 1
}
[ -x "$APP/Contents/Resources/bin/dimcode" ] || {
  echo "FAIL 缺少打包内核：$APP"
  exit 1
}

echo "==> packaged capability E2E ($APP)"
python3 "$ROOT/scripts/hiq-capabilities-e2e.py" \
  --app "$APP" \
  --agents "${HIQ_E2E_AGENTS:-codex}"

if [ "${HIQ_E2E_GATEWAY:-0}" = "1" ]; then
  echo "==> mobile gateway E2E"
  python3 "$ROOT/scripts/hiq-gateway-e2e.py" --app "$APP"
  echo "==> self-hosted relay E2E"
  python3 "$ROOT/scripts/hiq-relay-e2e.py" --app "$APP"
fi

echo "PASS smoke-app: packaged HIQ.app runtime, plugins, capabilities and external agent"
