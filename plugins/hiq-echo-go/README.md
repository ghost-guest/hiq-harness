# HIQ Echo (Go)

Official Go plugin example for HIQ. It is a standalone MCP stdio server built
with [`modelcontextprotocol/go-sdk`](https://github.com/modelcontextprotocol/go-sdk).

```bash
./scripts/build-plugins.sh
```

The build script writes `bin/hiq-echo-go`, which `mcp.json` points at. Install
the **plugin directory** (not the binary) from HIQ Settings → Plugins.

