#!/usr/bin/env bash
set -euo pipefail

# Fetch the upstream agent-beacon release used by HIQ's official Go plugin.
#
# Upstream is MIT-licensed. HIQ does not vendor the Go source here because the
# release archive is the same signed artifact every other harness installs;
# both `beacon` and `beacon-hooks` are copied into vendor/bin and stay out of
# Git. The checksum comes from the release's checksums.txt.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${BEACON_VERSION:-1.3.68}"
TAG="v${VERSION}"

case "$(uname -s)" in
  Darwin) OS="darwin" ;;
  *) echo "当前只支持 macOS 打包；收到：$(uname -s)"; exit 1 ;;
esac
case "$(uname -m)" in
  arm64|aarch64) ARCH="arm64" ;;
  x86_64|amd64) ARCH="amd64" ;;
  *) echo "不支持的 CPU 架构：$(uname -m)"; exit 1 ;;
esac

NAME="beacon_${VERSION}_${OS}_${ARCH}.tar.gz"
URL="https://github.com/Asymptote-Labs/agent-beacon/releases/download/${TAG}/${NAME}"
SUMS_URL="https://github.com/Asymptote-Labs/agent-beacon/releases/download/${TAG}/checksums.txt"
CACHE="${BEACON_CACHE:-${TMPDIR:-/tmp}/hiq-beacon-${VERSION}-${ARCH}.tar.gz}"
SUMS="${TMPDIR:-/tmp}/hiq-beacon-${VERSION}-checksums.txt"

echo "==> 读取 agent-beacon ${TAG} 校验和"
curl -fsSL --http1.1 --retry 10 --retry-all-errors --max-time 120 -o "$SUMS" "$SUMS_URL"
EXPECTED="$(awk -v name="$NAME" '$2 == name { print $1; exit }' "$SUMS")"
[ -n "$EXPECTED" ] || { echo "checksums.txt 里没有 $NAME"; exit 1; }

if [ -f "$CACHE" ] && [ "$(shasum -a 256 "$CACHE" | awk '{print $1}')" = "$EXPECTED" ]; then
  echo "==> 复用已校验缓存：$CACHE"
else
  echo "==> 下载 agent-beacon ${TAG} (${ARCH})"
  PART="${CACHE}.part"
  curl -fL --http1.1 --retry 20 --retry-all-errors --retry-delay 2 \
    --connect-timeout 20 --max-time 1800 -o "$PART" "$URL"
  ACTUAL="$(shasum -a 256 "$PART" | awk '{print $1}')"
  [ "$ACTUAL" = "$EXPECTED" ] || {
    echo "agent-beacon 校验失败：expected=$EXPECTED actual=$ACTUAL"
    exit 1
  }
  mv "$PART" "$CACHE"
fi

echo "==> 解包 beacon / beacon-hooks"
EXTRACT="$(mktemp -d "${TMPDIR:-/tmp}/hiq-beacon-extract.XXXXXX")"
tar -xzf "$CACHE" -C "$EXTRACT"
BEACON="$(find "$EXTRACT" -type f -name beacon -perm +111 | head -1)"
HOOKS="$(find "$EXTRACT" -type f -name beacon-hooks -perm +111 | head -1)"
[ -n "$BEACON" ] || { echo "压缩包里没有 beacon"; exit 1; }
[ -n "$HOOKS" ] || { echo "压缩包里没有 beacon-hooks"; exit 1; }

mkdir -p "$ROOT/vendor/bin" "$ROOT/vendor/licenses"
cp "$BEACON" "$ROOT/vendor/bin/beacon"
cp "$HOOKS" "$ROOT/vendor/bin/beacon-hooks"
chmod +x "$ROOT/vendor/bin/beacon" "$ROOT/vendor/bin/beacon-hooks"

curl -fsSL --http1.1 --retry 10 --max-time 60 \
  -o "$ROOT/vendor/licenses/beacon-LICENSE" \
  "https://raw.githubusercontent.com/Asymptote-Labs/agent-beacon/${TAG}/LICENSE"
cat > "$ROOT/vendor/licenses/beacon-NOTICE" <<NOTICE
agent-beacon ${TAG}
Source: https://github.com/Asymptote-Labs/agent-beacon
Archive: ${NAME}
SHA256: ${EXPECTED}
License: MIT (see beacon-LICENSE)
NOTICE

if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$ROOT/vendor/bin/beacon"
  codesign --force --sign - "$ROOT/vendor/bin/beacon-hooks"
fi

echo "==> 已安装：$ROOT/vendor/bin/beacon"
echo "==> 已安装：$ROOT/vendor/bin/beacon-hooks"
"$ROOT/vendor/bin/beacon" version
