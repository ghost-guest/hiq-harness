# HIQ Echo (Rust)

Official Rust plugin example for HIQ. It is a standalone MCP stdio server built
with [`modelcontextprotocol/rust-sdk`](https://github.com/modelcontextprotocol/rust-sdk).

```bash
./scripts/build-plugins.sh
```

The build script writes `bin/hiq-echo-rust`, which `mcp.json` points at. Install
the **plugin directory** (not the binary) from HIQ Settings → Plugins.

The `hiq-plugin.json` file is HIQ's distribution metadata. Dima reads
`dim-plugin.json`; HIQ uses the companion file to state the only supported
runtime (`rust` or `go`) without reinterpreting Dima's manifest.

