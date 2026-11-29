#!/usr/bin/env bash
# Build the HIQ macOS DMG from the same release app used by self-update.
#
# HIQ has no Developer ID certificate in this repository's build environment,
# so the app is ad-hoc signed with the stable designated requirement described
# in `bundle-macos.sh`. It is not notarized; Gatekeeper will warn on first
# launch and the release notes must say so. This script never claims otherwise.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$ROOT/dist/HIQ.app"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/apps/orbit/crates/orbit-pi/Cargo.toml" | head -1)"
case "$(uname -m)" in
  arm64) ARCH="aarch64" ;;
  x86_64) ARCH="x86_64" ;;
  *) echo "不支持的 macOS 架构：$(uname -m)"; exit 1 ;;
esac
DMG="$ROOT/dist/HIQ-$VERSION-$ARCH.dmg"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  ( cd "$ROOT" && PROFILE=release bash scripts/bundle-macos.sh )
fi
[ -d "$APP" ] || { echo "找不到 $APP"; exit 1; }

codesign --verify --deep --strict "$APP"

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/hiq-dmg.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/HIQ.app"
ln -s /Applications "$STAGE/Applications"
cp "$ROOT/apps/orbit/LICENSE" "$STAGE/LICENSE"
cp "$ROOT/apps/orbit/NOTICE" "$STAGE/NOTICE"
cat > "$STAGE/README.txt" <<'README'
HIQ

拖动 HIQ.app 到 Applications 文件夹完成安装。

这个构建使用 ad-hoc 签名，没有 Apple Developer ID 公证。首次打开如果被
Gatekeeper 拦截，请在 Finder 中右键 HIQ.app → 打开；或在“系统设置 →
隐私与安全性”里选择“仍要打开”。不要关闭 Gatekeeper 全局保护。

源码与问题反馈：https://github.com/ghost-guest/hiq-harness
README

rm -f "$DMG"
hdiutil create \
  -volname "HIQ $VERSION" \
  -srcfolder "$STAGE" \
  -ov \
  -format UDZO \
  "$DMG" >/dev/null

( cd "$ROOT/dist" && shasum -a 256 "$(basename "$DMG")" > "$(basename "$DMG").sha256" )
echo "已生成：$DMG"
echo "大小：$(du -h "$DMG" | cut -f1)"
echo "SHA256：$(cut -d' ' -f1 "$DMG.sha256")"
