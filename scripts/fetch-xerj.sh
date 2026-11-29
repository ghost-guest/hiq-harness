#!/usr/bin/env bash
set -euo pipefail

# Fetch the upstream XERJ release used by the official HIQ plugin.
#
# HIQ keeps the binary outside Git (`vendor/bin/` and plugin `bin/` are
# ignored). The engine source is Apache-2.0; upstream release binaries also
# contain proprietary Query-1 model crates, so this script downloads the
# upstream artifact instead of vendoring it into HIQ.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${XERJ_VERSION:-v1.0.0-rc.105}"
DEST="${XERJ_DEST:-$ROOT/vendor/bin/xerj}"

case "$(uname -m)" in
  arm64|aarch64) ARCH="aarch64" ;;
  x86_64|amd64) ARCH="x86_64" ;;
  *) echo "不支持的 CPU 架构：$(uname -m)"; exit 1 ;;
esac
case "$(uname -s)" in
  Darwin) OS="apple-darwin" ;;
  *) echo "当前只打包 macOS；收到：$(uname -s)"; exit 1 ;;
esac

NAME="xerj-${VERSION#v}-${ARCH}-${OS}.tar.gz"
URL="https://github.com/xerj-org/xerj/releases/download/${VERSION}/${NAME}"
CACHE="${XERJ_CACHE:-${TMPDIR:-/tmp}/hiq-xerj-${VERSION}-${ARCH}.tar.gz}"

echo "==> 下载 XERJ ${VERSION} (${ARCH})"
curl -fL --retry 5 --retry-delay 3 --max-time 900 -C - -o "$CACHE" "$URL"

echo "==> 校验 SHA256"
CHECKSUM_URL="${URL}.sha256"
EXPECTED="$(curl -fsSL --max-time 30 "$CHECKSUM_URL" | awk '{print $1}' | head -1)"
ACTUAL="$(shasum -a 256 "$CACHE" | awk '{print $1}')"
[ -n "$EXPECTED" ] && [ "$EXPECTED" = "$ACTUAL" ] || {
  echo "XERJ 校验失败：expected=$EXPECTED actual=$ACTUAL"
  exit 1
}

echo "==> 解包到 $DEST"
EXTRACT="$(mktemp -d "${TMPDIR:-/tmp}/hiq-xerj-extract.XXXXXX")"
tar -xzf "$CACHE" -C "$EXTRACT"
BIN="$(find "$EXTRACT" -type f -name xerj -perm +111 | head -1)"
[ -n "$BIN" ] || { echo "压缩包里没有 xerj"; exit 1; }
mkdir -p "$(dirname "$DEST")"
cp "$BIN" "$DEST"
chmod +x "$DEST"
if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$DEST"
fi
echo "==> 已安装：$DEST"
"$DEST" --version
