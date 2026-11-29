# hiq-beacon

HIQ's official Go plugin for [Asymptote Labs agent-beacon](https://github.com/Asymptote-Labs/agent-beacon),
pinned to `v1.3.68` (MIT).

`bin/hiq-beacon` is HIQ's Go launcher. It delegates all event mapping and MCP
tools to the upstream `beacon` / `beacon-hooks` binaries and only supplies:

- isolated state under `HIQ_BEACON_HOME`;
- the runtime log at `HIQ_BEACON_LOG`;
- the `mcp serve --transport stdio --log-path ...` invocation;
- the isolated `HOME` used by `beacon-hooks` so HIQ never writes `~/.beacon`.

Run `scripts/fetch-beacon.sh` before building the plugin. Upstream binaries are
not committed to Git.
