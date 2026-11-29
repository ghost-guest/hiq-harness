# HIQ XERJ

Official HIQ Rust plugin for [`xerj-org/xerj`](https://github.com/xerj-org/xerj),
an Apache-2.0 local search engine and MCP server for code, docs, logs, JSONL,
CSV and PDFs.

`bin/hiq-xerj` is HIQ's small Rust launcher. It:

1. starts a local XERJ node on `127.0.0.1:9399` if none is listening;
2. points `XERJ_URL` at that node;
3. replaces itself with upstream `xerj mcp`, so the full upstream MCP tool
   surface is available without HIQ reimplementing it.

The node is started with upstream `--detach`, so it survives an individual
session or MCP connection ending. HIQ sets `XERJ_DISABLE_FEEDBACK=true`: XERJ's
optional field-report and corpus-feedback network calls stay off.

In a session without a role, all XERJ tools are available. A role that sets a
tool allowlist only mounts XERJ when at least one `xerj_*` tool is listed;
otherwise `xerj_autoindex_remove` and the other write tools would bypass the
role boundary. XERJ does not yet expose per-tool filtering upstream, so a role
that opts in accepts the upstream server's full 25-tool surface.

Build and stage the plugin package:

```bash
./scripts/fetch-xerj.sh
./scripts/build-plugins.sh
```

Then install the **plugin directory** `plugins/hiq-xerj` from HIQ Settings →
Plugins. HIQ also attaches the same launcher automatically to new sessions
when `hiq-xerj` is bundled in `HIQ.app/Contents/Resources/bin`.

The upstream engine source is Apache-2.0. The official release binary fetched
by `scripts/fetch-xerj.sh` is built by upstream from a tree that also contains
proprietary XERJ Query-1 model crates; the model is off unless the node is
started with `--facts-model-dir`. HIQ does not vendor or redistribute that
binary; the fetch script downloads it from the upstream release on demand.
