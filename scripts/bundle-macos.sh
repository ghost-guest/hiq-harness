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
      -p hiq-external-runner \
      -p hiq-xerj \
      -p hiq-rtk-shell )
fi

UI_BIN="$ORBIT/target/$TARGET_DIR/orbit-pi"
BRIDGE_BIN="$ROOT/target/$TARGET_DIR/orbit-dim-bridge"
MEMORY_MCP_BIN="$ROOT/target/$TARGET_DIR/hiq-memory-mcp"
TOOLS_MCP_BIN="$ROOT/target/$TARGET_DIR/hiq-tools-mcp"
GATEWAY_BIN="$ROOT/target/$TARGET_DIR/hiq-gateway"
RELAY_BIN="$ROOT/target/$TARGET_DIR/hiq-relay"
PROXY_BIN="$ROOT/target/$TARGET_DIR/hiq-proxy"
EXTERNAL_RUNNER_BIN="$ROOT/target/$TARGET_DIR/hiq-external-runner"
XERJ_LAUNCHER_BIN="$ROOT/target/$TARGET_DIR/hiq-xerj"
RTK_SHELL_BIN="$ROOT/target/$TARGET_DIR/hiq-rtk-shell"
[ -x "$UI_BIN" ] || { echo "构建后找不到 $UI_BIN"; exit 1; }
[ -x "$BRIDGE_BIN" ] || { echo "构建后找不到 $BRIDGE_BIN"; exit 1; }
for binary in "$MEMORY_MCP_BIN" "$TOOLS_MCP_BIN" "$GATEWAY_BIN" "$RELAY_BIN" "$PROXY_BIN" "$EXTERNAL_RUNNER_BIN" "$XERJ_LAUNCHER_BIN" "$RTK_SHELL_BIN"; do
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

XERJ_BIN="${XERJ_BIN:-}"
if [ -z "$XERJ_BIN" ]; then
  for candidate in \
    "$ROOT/vendor/bin/xerj" \
    "$ROOT/plugins/hiq-xerj/bin/xerj" \
    "$(command -v xerj 2>/dev/null || true)"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then
      XERJ_BIN="$candidate"
      break
    fi
  done
fi
if [ -z "$XERJ_BIN" ]; then
  echo "警告：未找到 xerj，HIQ 的 XERJ 能力将不可用。运行 scripts/fetch-xerj.sh 后重新打包。"
fi

BEACON_LAUNCHER_BIN="$ROOT/plugins/hiq-beacon/bin/hiq-beacon"
if [ ! -x "$BEACON_LAUNCHER_BIN" ]; then
  echo "构建 agent-beacon Go 启动器…"
  mkdir -p "$ROOT/plugins/hiq-beacon/bin"
  ( cd "$ROOT/plugins/hiq-beacon" && go build -trimpath -o bin/hiq-beacon . )
fi
BEACON_BIN="${BEACON_BIN:-}"
BEACON_HOOKS_BIN="${BEACON_HOOKS_BIN:-}"
for candidate in "$ROOT/vendor/bin/beacon" "$ROOT/plugins/hiq-beacon/bin/beacon"; do
  if [ -z "$BEACON_BIN" ] && [ -x "$candidate" ]; then
    BEACON_BIN="$candidate"
  fi
done
for candidate in "$ROOT/vendor/bin/beacon-hooks" "$ROOT/plugins/hiq-beacon/bin/beacon-hooks"; do
  if [ -z "$BEACON_HOOKS_BIN" ] && [ -x "$candidate" ]; then
    BEACON_HOOKS_BIN="$candidate"
  fi
done
[ -x "$BEACON_LAUNCHER_BIN" ] || { echo "找不到 hiq-beacon 启动器"; exit 1; }
[ -n "$BEACON_BIN" ] && [ -x "$BEACON_BIN" ] || {
  echo "找不到 agent-beacon。运行 scripts/fetch-beacon.sh 后重新打包。"
  exit 1
}
[ -n "$BEACON_HOOKS_BIN" ] && [ -x "$BEACON_HOOKS_BIN" ] || {
  echo "找不到 beacon-hooks。运行 scripts/fetch-beacon.sh 后重新打包。"
  exit 1
}

# RTK 的完整版包含 BUSL-1.1 compression engine，不能随 HIQ 分发。
# 只接受 fetch-rtk.sh 下载并校验过的 Apache-2.0 `rtk-oss`。
RTK_BIN="${RTK_BIN:-$ROOT/vendor/bin/rtk}"
if [ "$RTK_BIN" != "$ROOT/vendor/bin/rtk" ] && [ "${HIQ_ALLOW_EXTERNAL_RTK:-0}" != "1" ]; then
  echo "RTK_BIN 必须指向 vendor/bin/rtk（rtk-oss）。"
  echo "如确需使用外部构建，显式设置 HIQ_ALLOW_EXTERNAL_RTK=1，并自行确认许可证。"
  exit 1
fi
[ -x "$RTK_BIN" ] || {
  echo "找不到 rtk-oss：$RTK_BIN"
  echo "先运行 scripts/fetch-rtk.sh 再重新打包。"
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
cp "$XERJ_LAUNCHER_BIN" "$APP/Contents/Resources/bin/hiq-xerj"
cp "$BEACON_LAUNCHER_BIN" "$APP/Contents/Resources/bin/hiq-beacon"
cp "$BEACON_BIN" "$APP/Contents/Resources/bin/beacon"
cp "$BEACON_HOOKS_BIN" "$APP/Contents/Resources/bin/beacon-hooks"
mkdir -p "$APP/Contents/Resources/bin/hiq-shell"
cp "$RTK_SHELL_BIN" "$APP/Contents/Resources/bin/hiq-shell/bash"
if [ -n "$RTK_BIN" ]; then
  cp "$RTK_BIN" "$APP/Contents/Resources/bin/rtk"
fi
if [ -d "$ROOT/vendor/licenses" ]; then
  mkdir -p "$APP/Contents/Resources/licenses"
  cp "$ROOT"/vendor/licenses/*-LICENSE "$APP/Contents/Resources/licenses/"
  for notice in "$ROOT"/vendor/licenses/*-NOTICE; do
    [ -e "$notice" ] || continue
    cp "$notice" "$APP/Contents/Resources/licenses/"
  done
fi
if [ -n "$XERJ_BIN" ]; then
  cp "$XERJ_BIN" "$APP/Contents/Resources/bin/xerj"
fi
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
export HIQ_XERJ_LAUNCHER="$RESOURCES/bin/hiq-xerj"
export HIQ_BEACON="$RESOURCES/bin/hiq-beacon"
export HIQ_BEACON_BIN="$RESOURCES/bin/beacon"
export HIQ_BEACON_HOOKS="$RESOURCES/bin/beacon-hooks"
export HIQ_BEACON_HOME="${HIQ_BEACON_HOME:-$HOME/Library/Application Support/HIQ/beacon}"
export HIQ_BEACON_LOG="${HIQ_BEACON_LOG:-$HIQ_BEACON_HOME/runtime.jsonl}"
if [ -x "$RESOURCES/bin/hiq-shell/bash" ]; then
  export HIQ_RTK_SHELL="${HIQ_RTK_SHELL:-$RESOURCES/bin/hiq-shell/bash}"
fi
if [ -x "$RESOURCES/bin/rtk" ]; then
  export HIQ_RTK_BIN="${HIQ_RTK_BIN:-$RESOURCES/bin/rtk}"
fi
if [ -x "$RESOURCES/bin/xerj" ]; then
  export HIQ_XERJ_BIN="${HIQ_XERJ_BIN:-$RESOURCES/bin/xerj}"
fi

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
  "$APP/Contents/Resources/bin/hiq-xerj" \
  "$APP/Contents/Resources/bin/hiq-beacon" \
  "$APP/Contents/Resources/bin/beacon" \
  "$APP/Contents/Resources/bin/beacon-hooks" \
  "$APP/Contents/Resources/bin/hiq-shell/bash" \
  "$APP/Contents/Resources/bin/agent-desktop" \
  "$APP/Contents/Resources/bin/agent-desktop-macos-helper"
if [ -n "$RTK_BIN" ]; then
  chmod +x "$APP/Contents/Resources/bin/rtk"
fi
if [ -n "$XERJ_BIN" ]; then
  chmod +x "$APP/Contents/Resources/bin/xerj"
fi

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
if ! command -v codesign >/dev/null 2>&1; then
  echo "缺少 codesign，无法生成稳定的 TCC 身份"
  exit 1
fi

# TCC records the designated requirement when the user grants Accessibility.
# Without an explicit `-r`, ad-hoc signing generates `designated => cdhash ...`;
# every self-update changes the cdhash, so System Settings keeps showing HIQ as
# enabled while the newly built process is denied. Anchor the requirement to a
# stable identifier instead. The executable is responsible for its own TCC
# identity, so HIQApp intentionally shares the bundle id with HIQ.app.
sign_designated() {
  local path="$1"
  local identifier="$2"
  codesign --force --sign - \
    --identifier "$identifier" \
    -r="designated => identifier \"$identifier\"" \
    "$path"
}

sign_designated "$APP/Contents/MacOS/HIQApp" "$BUNDLE_ID"
sign_designated "$APP/Contents/Resources/bin/dima-bridge" "$BUNDLE_ID.dima-bridge"
sign_designated "$APP/Contents/Resources/bin/dimcode" "$BUNDLE_ID.dimcode"
sign_designated "$APP/Contents/Resources/bin/hiq-shell/bash" "$BUNDLE_ID.rtk-shell"
for binary in \
  hiq-memory-mcp hiq-tools-mcp hiq-gateway hiq-relay hiq-proxy \
  hiq-external-runner hiq-xerj hiq-beacon beacon beacon-hooks agent-desktop-macos-helper agent-desktop; do
  sign_designated \
    "$APP/Contents/Resources/bin/$binary" \
    "$BUNDLE_ID.$binary"
done
if [ -n "$RTK_BIN" ]; then
  sign_designated "$APP/Contents/Resources/bin/rtk" "$BUNDLE_ID.rtk"
fi
if [ -n "$XERJ_BIN" ]; then
  sign_designated "$APP/Contents/Resources/bin/xerj" "$BUNDLE_ID.xerj"
fi

# Sign the bundle last: signing it seals the nested executable signatures above.
sign_designated "$APP" "$BUNDLE_ID"
codesign --verify --deep --strict "$APP"
echo "签名要求：$(codesign -dr - "$APP" 2>&1 | tail -1)"

echo "已打包：$APP"
echo "大小：$(du -sh "$APP" | cut -f1)"
echo "启动：open \"$APP\""
