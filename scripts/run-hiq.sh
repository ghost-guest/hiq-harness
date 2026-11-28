#!/usr/bin/env bash
# Build and launch the HIQ desktop app.
#
# Dima's App Server is started by `orbit-dim-bridge` on first use, so opening
# the bundle is enough. `DEV=1` reuses an existing bundle without rebuilding.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${PROFILE:-debug}"
APP="${HIQ_APP:-$ROOT/dist/HIQ.app}"

if [ "${DEV:-0}" != "1" ]; then
  PROFILE="$PROFILE" bash "$ROOT/scripts/bundle-macos.sh"
fi
[ -d "$APP" ] || {
  echo "找不到 app：$APP"
  echo "先运行：PROFILE=$PROFILE bash scripts/bundle-macos.sh"
  exit 1
}

open -n "$APP"
