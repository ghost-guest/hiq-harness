#!/bin/bash
# Build the self-contained HIQ desktop app.
#
# The UI is Orbit's native GPUI shell (apps/orbit, Apache-2.0); the agent
# runtime is Dima's App Server, and `orbit-dim-bridge` is the process-boundary
# adapter between Orbit's pi RPC dialect and Dima's v4 Unix-socket protocol.
#
# Usage:
#   bash scripts/bundle-macos.sh
#   PROFILE=release bash scripts/bundle-macos.sh
#   DIMCODE_BIN=/path/to/dimcode bash scripts/bundle-macos.sh
#   DIM_SOURCE=/path/to/dim bash scripts/bundle-macos.sh

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ORBIT="$ROOT/apps/orbit"
APP_NAME="HIQ"
EXEC_NAME="HIQ"
BUNDLE_ID="dev.hiq.desktop"
PROFILE="${PROFILE:-debug}"
APP="$ROOT/dist/$APP_NAME.app"
ICON="$ORBIT/assets/icons/icon.icns"
MODEL_CONFIG="${HIQ_DIM_MODEL_CONFIG:-$ROOT/resources/dima-models.json}"

case "$PROFILE" in
  release) TARGET_DIR="release"; BUILD_ARGS=(--release) ;;
  debug)   TARGET_DIR="debug";   BUILD_ARGS=() ;;
  *) echo "PROFILE 只能是 release 或 debug，收到：$PROFILE"; exit 1 ;;
esac

[ -f "$ICON" ] || { echo "缺图标：$ICON"; exit 1; }
[ -f "$MODEL_CONFIG" ] || { echo "缺 Dima 模型配置：$MODEL_CONFIG"; exit 1; }

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  echo "构建 Orbit 桌面层（${PROFILE}）…"
  ( cd "$ORBIT" && cargo build ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"} -p orbit-pi )
  echo "构建 HIQ Rust 进程（${PROFILE}）…"
  ( cd "$ROOT" && cargo build ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"} \
      -p orbit-dim-bridge \
      -p hiq-memory-mcp \
      -p hiq-tools-mcp \
      -p hiq-gateway \
      -p hiq-relay \
      -p hiq-proxy \
      -p hiq-external-runner )
fi

UI_BIN="$ORBIT/target/$TARGET_DIR/orbit-pi"
BRIDGE_BIN="$ROOT/target/$TARGET_DIR/orbit-dim-bridge"
MEMORY_MCP_BIN="$ROOT/target/$TARGET_DIR/hiq-memory-mcp"
TOOLS_MCP_BIN="$ROOT/target/$TARGET_DIR/hiq-tools-mcp"
GATEWAY_BIN="$ROOT/target/$TARGET_DIR/hiq-gateway"
RELAY_BIN="$ROOT/target/$TARGET_DIR/hiq-relay"
PROXY_BIN="$ROOT/target/$TARGET_DIR/hiq-proxy"
EXTERNAL_RUNNER_BIN="$ROOT/target/$TARGET_DIR/hiq-external-runner"
[ -x "$UI_BIN" ] || { echo "构建后找不到 $UI_BIN"; exit 1; }
[ -x "$BRIDGE_BIN" ] || { echo "构建后找不到 $BRIDGE_BIN"; exit 1; }
for binary in "$MEMORY_MCP_BIN" "$TOOLS_MCP_BIN" "$GATEWAY_BIN" "$RELAY_BIN" "$PROXY_BIN" "$EXTERNAL_RUNNER_BIN"; do
  [ -x "$binary" ] || { echo "构建后找不到 $binary"; exit 1; }
done

if [ -z "${DIMCODE_BIN:-}" ] && [ -n "${DIM_SOURCE:-}" ]; then
  echo "构建 Dima 内核（${PROFILE}）…"
  ( cd "$DIM_SOURCE" && cargo build ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"} -p dim-app-server )
  DIMCODE_BIN="$DIM_SOURCE/target/$TARGET_DIR/dimcode"
fi
if [ -z "${DIMCODE_BIN:-}" ]; then
  for candidate in \
    "$ROOT/vendor/bin/dimcode" \
    "$(command -v dimcode 2>/dev/null || true)"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then
      DIMCODE_BIN="$candidate"
      break
    fi
  done
fi
[ -n "${DIMCODE_BIN:-}" ] && [ -x "$DIMCODE_BIN" ] || {
  echo "找不到 dimcode。设置 DIMCODE_BIN，或 DIM_SOURCE 指向 Dima 源码。"
  exit 1
}

AGENT_DESKTOP_BIN="${AGENT_DESKTOP_BIN:-}"
AGENT_DESKTOP_HELPER_BIN="${AGENT_DESKTOP_HELPER_BIN:-}"
if [ -z "$AGENT_DESKTOP_BIN" ]; then
  for candidate in \
    "$ROOT/vendor/bin/agent-desktop" \
    "$(command -v agent-desktop 2>/dev/null || true)"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then
      AGENT_DESKTOP_BIN="$candidate"
      break
    fi
  done
fi
if [ -z "$AGENT_DESKTOP_HELPER_BIN" ] && [ -n "$AGENT_DESKTOP_BIN" ]; then
  for candidate in \
    "$(dirname "$AGENT_DESKTOP_BIN")/agent-desktop-macos-helper" \
    "$ROOT/vendor/bin/agent-desktop-macos-helper"; do
    if [ -x "$candidate" ]; then
      AGENT_DESKTOP_HELPER_BIN="$candidate"
      break
    fi
  done
fi
[ -n "$AGENT_DESKTOP_BIN" ] && [ -x "$AGENT_DESKTOP_BIN" ] || {
  echo "找不到 agent-desktop。设置 AGENT_DESKTOP_BIN，或把二进制放到 vendor/bin。"
  exit 1
}
[ -n "$AGENT_DESKTOP_HELPER_BIN" ] && [ -x "$AGENT_DESKTOP_HELPER_BIN" ] || {
  echo "找不到 agent-desktop-macos-helper（必须与 agent-desktop 同目录）。"
  exit 1
}

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ORBIT/crates/orbit-pi/Cargo.toml" | head -1)"

echo "组装 $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin"
cp "$UI_BIN" "$APP/Contents/MacOS/HIQApp"
cp "$BRIDGE_BIN" "$APP/Contents/Resources/bin/dima-bridge"
cp "$DIMCODE_BIN" "$APP/Contents/Resources/bin/dimcode"
cp "$MEMORY_MCP_BIN" "$APP/Contents/Resources/bin/hiq-memory-mcp"
cp "$TOOLS_MCP_BIN" "$APP/Contents/Resources/bin/hiq-tools-mcp"
cp "$GATEWAY_BIN" "$APP/Contents/Resources/bin/hiq-gateway"
cp "$RELAY_BIN" "$APP/Contents/Resources/bin/hiq-relay"
cp "$PROXY_BIN" "$APP/Contents/Resources/bin/hiq-proxy"
cp "$EXTERNAL_RUNNER_BIN" "$APP/Contents/Resources/bin/hiq-external-runner"
cp "$AGENT_DESKTOP_BIN" "$APP/Contents/Resources/bin/agent-desktop"
cp "$AGENT_DESKTOP_HELPER_BIN" "$APP/Contents/Resources/bin/agent-desktop-macos-helper"
cp "$MODEL_CONFIG" "$APP/Contents/Resources/dima-models.json"
cp "$ICON" "$APP/Contents/Resources/icon.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"

cat > "$APP/Contents/MacOS/$EXEC_NAME" <<'LAUNCHER'
#!/bin/bash
set -euo pipefail

CONTENTS="$(cd "$(dirname "$0")/.." && pwd)"
RESOURCES="$CONTENTS/Resources"

export PI_BIN="${PI_BIN:-$RESOURCES/bin/dima-bridge}"
UPDATE_ROOT="${HIQ_DIMA_UPDATE_ROOT:-$HOME/Library/Application Support/Dima/updates}"
DIMA_BIN="$RESOURCES/bin/dimcode"
if [ -x "$UPDATE_ROOT/current/bin/dimcode" ]; then
  DIMA_BIN="$UPDATE_ROOT/current/bin/dimcode"
fi
export HIQ_DIM_BIN="${HIQ_DIM_BIN:-$DIMA_BIN}"
export HIQ_DIM_MODEL_CONFIG="${HIQ_DIM_MODEL_CONFIG:-$RESOURCES/dima-models.json}"
export HIQ_DIM_ROOT="${HIQ_DIM_ROOT:-$HOME/Library/Application Support/HIQ/dima}"
export HIQ_DIM_HOME="${HIQ_DIM_HOME:-$HIQ_DIM_ROOT/runtime}"
export HIQ_DIM_SOCKET="${HIQ_DIM_SOCKET:-$HIQ_DIM_ROOT/daemon.sock}"
export HIQ_DIM_PROVIDER="${HIQ_DIM_PROVIDER:-magpie}"
export HIQ_DIM_MODEL="${HIQ_DIM_MODEL:-auto/deepseek-v4.1-flash}"
export HIQ_DIM_RPC_TIMEOUT_SECS="${HIQ_DIM_RPC_TIMEOUT_SECS:-600}"
export PI_CODING_AGENT_DIR="${PI_CODING_AGENT_DIR:-$HIQ_DIM_ROOT/agent}"
export DIM_USER_AGENT="${DIM_USER_AGENT:-hiq/__HIQ_VERSION__}"
export HIQ_MEMORY_MCP="$RESOURCES/bin/hiq-memory-mcp"
export HIQ_TOOLS_MCP="$RESOURCES/bin/hiq-tools-mcp"
export HIQ_GATEWAY_BIN="$RESOURCES/bin/hiq-gateway"
export HIQ_EXTERNAL_RUNNER="$RESOURCES/bin/hiq-external-runner"
export HIQ_AGENT_DESKTOP_BIN="$RESOURCES/bin/agent-desktop"

exec "$CONTENTS/MacOS/HIQApp" "$@"
LAUNCHER
sed -i '' "s/__HIQ_VERSION__/$VERSION/g" "$APP/Contents/MacOS/$EXEC_NAME"
chmod +x "$APP/Contents/MacOS/$EXEC_NAME" \
  "$APP/Contents/MacOS/HIQApp" \
  "$APP/Contents/Resources/bin/dima-bridge" \
  "$APP/Contents/Resources/bin/dimcode" \
  "$APP/Contents/Resources/bin/hiq-memory-mcp" \
  "$APP/Contents/Resources/bin/hiq-tools-mcp" \
  "$APP/Contents/Resources/bin/hiq-gateway" \
  "$APP/Contents/Resources/bin/hiq-relay" \
  "$APP/Contents/Resources/bin/hiq-proxy" \
  "$APP/Contents/Resources/bin/hiq-external-runner" \
  "$APP/Contents/Resources/bin/agent-desktop" \
  "$APP/Contents/Resources/bin/agent-desktop-macos-helper"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleLocalizations</key>
    <array>
        <string>en</string>
        <string>zh-CN</string>
        <string>ja</string>
        <string>ko</string>
        <string>es</string>
        <string>fr</string>
        <string>de</string>
        <string>pt-BR</string>
        <string>ru</string>
        <string>it</string>
    </array>
    <key>CFBundleExecutable</key>
    <string>${EXEC_NAME}</string>
    <key>CFBundleIconFile</key>
    <string>icon</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAppleEventsUsageDescription</key>
    <string>HIQ uses macOS accessibility and automation to operate apps you explicitly ask it to control.</string>
</dict>
</plist>
PLIST

plutil -lint "$APP/Contents/Info.plist" >/dev/null
if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$APP/Contents/MacOS/HIQApp" 2>/dev/null || true
  codesign --force --sign - "$APP/Contents/Resources/bin/dima-bridge" 2>/dev/null || true
  codesign --force --sign - "$APP/Contents/Resources/bin/dimcode" 2>/dev/null || true
  for binary in \
    hiq-memory-mcp hiq-tools-mcp hiq-gateway hiq-relay hiq-external-runner \
    agent-desktop-macos-helper agent-desktop; do
    codesign --force --sign - "$APP/Contents/Resources/bin/$binary" 2>/dev/null || true
  done
  codesign --force --sign - --identifier "$BUNDLE_ID" "$APP" 2>/dev/null \
    || echo "签名跳过（本地运行不受影响）"
else
  echo "未找到 codesign，跳过 ad-hoc 签名"
fi

echo "已打包：$APP"
echo "大小：$(du -sh "$APP" | cut -f1)"
echo "启动：open \"$APP\""
