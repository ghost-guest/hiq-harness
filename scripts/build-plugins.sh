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

echo "==> plugin binaries"
file "$ROOT/plugins/hiq-echo-rust/bin/hiq-echo-rust" \
  "$ROOT/plugins/hiq-echo-go/bin/hiq-echo-go"
