#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

echo "==> build Rust plugin (rmcp)"
cargo build --release --manifest-path "$ROOT/plugins/hiq-echo-rust/Cargo.toml"
mkdir -p "$ROOT/plugins/hiq-echo-rust/bin"
cp "$ROOT/plugins/hiq-echo-rust/target/release/hiq-echo-rust" \
  "$ROOT/plugins/hiq-echo-rust/bin/hiq-echo-rust"
if command -v codesign >/dev/null 2>&1; then
  # `cargo` leaves the release binary linker-signed. A copied Rust executable
  # with that incomplete signature is killed by the macOS loader as soon as an
  # MCP host starts it, which then looks like a Dima session-create hang. Ad-hoc
  # signing after the copy makes the installed plugin executable.
  codesign --force --sign - "$ROOT/plugins/hiq-echo-rust/bin/hiq-echo-rust"
fi

echo "==> build Go plugin (modelcontextprotocol/go-sdk)"
mkdir -p "$ROOT/plugins/hiq-echo-go/bin"
(
  cd "$ROOT/plugins/hiq-echo-go"
  go mod tidy
  go build -trimpath -o bin/hiq-echo-go .
)
if command -v codesign >/dev/null 2>&1; then
  # Go's linker signature is valid on current macOS, but sign both official
  # runtimes through the same path so a future toolchain cannot make the two
  # plugins behave differently.
  codesign --force --sign - "$ROOT/plugins/hiq-echo-go/bin/hiq-echo-go"
fi

echo "==> build Go plugin launcher (agent-beacon)"
mkdir -p "$ROOT/plugins/hiq-beacon/bin"
(
  cd "$ROOT/plugins/hiq-beacon"
  go build -trimpath -o bin/hiq-beacon .
)
if [ -x "$ROOT/vendor/bin/beacon" ] && [ -x "$ROOT/vendor/bin/beacon-hooks" ]; then
  cp "$ROOT/vendor/bin/beacon" "$ROOT/plugins/hiq-beacon/bin/beacon"
  cp "$ROOT/vendor/bin/beacon-hooks" "$ROOT/plugins/hiq-beacon/bin/beacon-hooks"
else
  echo "缺 vendor/bin/beacon 或 beacon-hooks；先运行 scripts/fetch-beacon.sh"
  exit 1
fi
if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$ROOT/plugins/hiq-beacon/bin/hiq-beacon"
  codesign --force --sign - "$ROOT/plugins/hiq-beacon/bin/beacon"
  codesign --force --sign - "$ROOT/plugins/hiq-beacon/bin/beacon-hooks"
fi

echo "==> stage XERJ plugin (upstream Rust MCP server)"
cargo build --release -p hiq-xerj
mkdir -p "$ROOT/plugins/hiq-xerj/bin"
cp "$ROOT/target/release/hiq-xerj" "$ROOT/plugins/hiq-xerj/bin/hiq-xerj"
if [ -x "$ROOT/vendor/bin/xerj" ]; then
  cp "$ROOT/vendor/bin/xerj" "$ROOT/plugins/hiq-xerj/bin/xerj"
else
  echo "警告：vendor/bin/xerj 不存在；先运行 scripts/fetch-xerj.sh"
fi
if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$ROOT/plugins/hiq-xerj/bin/hiq-xerj"
  if [ -x "$ROOT/plugins/hiq-xerj/bin/xerj" ]; then
    codesign --force --sign - "$ROOT/plugins/hiq-xerj/bin/xerj"
  fi
fi

echo "==> plugin binaries"
file "$ROOT/plugins/hiq-echo-rust/bin/hiq-echo-rust" \
  "$ROOT/plugins/hiq-echo-go/bin/hiq-echo-go" \
  "$ROOT/plugins/hiq-beacon/bin/hiq-beacon" \
  "$ROOT/plugins/hiq-xerj/bin/hiq-xerj"
