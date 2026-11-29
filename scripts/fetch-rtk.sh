#!/usr/bin/env bash
# Fetch the Apache-2.0 RTK OSS release used by HIQ.
#
# HIQ deliberately does not use the full RTK build: its compression engine is
# BUSL-1.1. `rtk-oss` contains the hook core and command filters, which is all
# the execution-shell wrapper needs. The binary is not committed; this script
# pins the release and verifies the upstream checksums file.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${RTK_VERSION:-v1.2.1}"
VERSION_NUM="${VERSION#v}"

case "$(uname -m)" in
  arm64) TARGET="aarch64-apple-darwin" ;;
  x86_64) TARGET="x86_64-apple-darwin" ;;
  *)
    echo "不支持的 macOS 架构：$(uname -m)"
    exit 1
    ;;
esac

ASSET="rtk-oss-${TARGET}.tar.gz"
DEST="$ROOT/vendor/bin/rtk"
LICENSE="$ROOT/vendor/licenses/rtk-LICENSE"

if [ -x "$DEST" ] && "$DEST" --version 2>/dev/null | grep -q "rtk ${VERSION_NUM}"; then
  echo "RTK OSS ${VERSION} 已存在：$DEST"
  exit 0
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/hiq-rtk.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

URL="https://github.com/rtk-ai/rtk/releases/download/${VERSION}"
echo "下载 RTK OSS ${VERSION}（${TARGET}）…"
curl -fsSL --proto '=https' --tlsv1.2 \
  --retry 3 --retry-delay 2 --connect-timeout 15 --max-time 180 \
  -o "$TMP/$ASSET" "$URL/$ASSET"
curl -fsSL --proto '=https' --tlsv1.2 \
  --retry 3 --retry-delay 2 --connect-timeout 15 --max-time 60 \
  -o "$TMP/checksums.txt" "$URL/checksums.txt"

(
  cd "$TMP"
  grep -E "^[0-9a-f]{64}  ${ASSET}$" checksums.txt \
    | shasum -a 256 -c -
)

tar -xzf "$TMP/$ASSET" -C "$TMP"
[ -x "$TMP/rtk" ] || {
  echo "RTK 压缩包内没有可执行文件：$TMP/rtk"
  exit 1
}

mkdir -p "$ROOT/vendor/bin" "$(dirname "$LICENSE")"
install -m 0755 "$TMP/rtk" "$DEST"
if [ -f "$TMP/LICENSE" ]; then
  install -m 0644 "$TMP/LICENSE" "$LICENSE"
fi
xattr -d com.apple.quarantine "$DEST" 2>/dev/null || true

echo "已安装：$DEST"
"$DEST" --version
