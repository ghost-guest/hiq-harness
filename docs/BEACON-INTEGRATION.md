# HIQ × agent-beacon

HIQ 集成 [`Asymptote-Labs/agent-beacon`](https://github.com/Asymptote-Labs/agent-beacon)
的本地活动采集与项目记忆能力。上游固定为 `v1.3.68`
（commit `bb827b99d0ef6089db2e9d6b5c959ed426cc6dd8`，MIT）。

HIQ 不复制 Beacon 的事件映射、MCP server、记忆存储或 Intel 实现。它只在
进程边界上补三件事：

1. 把 Dima 的生命周期翻译成 Beacon 已经接受的 Pi-family envelope；
2. 让 Beacon 的可执行文件和状态目录都落在 HIQ 自己的目录；
3. 用 Dima 的 `session.mcp_temporary` 把 Beacon MCP 按会话挂载。

## 上游证据

以下行号对应固定 commit，不是浮动 `main`：

| 能力 | 上游实现 |
|---|---|
| Pi-family envelope | `cli/beacon-hooks/cmd/pi_family.go:103` `endpointEvents` |
| 基础字段 | `cli/beacon-hooks/cmd/pi_family.go:280` `baseFields` |
| 工具参数归一化 | `cli/beacon-hooks/cmd/pi_family.go:775` `toolFields` |
| 工具结果事件 | `cli/beacon-hooks/cmd/pi_family.go:939` `toolResultEvents` |
| assistant 消息与 usage | `cli/beacon-hooks/cmd/pi_family.go:1312` `messageEndEvents`、`:1390` `piUsage` |
| hook CLI 参数 | `cli/beacon-hooks/cmd/root.go:47-49` `--platform`、`--log`、`--config` |
| 本地日志路径 | `cli/beacon-hooks/internal/logging/logging.go:776-787` `endpointLogPath` |
| MCP 启动参数 | `cli/beacon/cmd/mcp.go:63-64` `--log-path`、`--transport` |
| MCP stdio | `cli/beacon/internal/mcpserver/server.go:132-158` `ToolNames` / `HasExpectedTools` / `ServeStdio` |
| MCP 工具注册 | `cli/beacon/internal/mcpserver/server.go:253` `listTools`、`:284` `registerTools` |
| memory 工具 | `cli/beacon/internal/mcpserver/server.go:336` `search_memory`、`:377` `get_memory_context` |

HIQ 适配层只做参数与环境装配：

- Rust 事件适配：`crates/orbit-dim-bridge/src/beacon.rs`
- Rust 生命周期接线：`crates/orbit-dim-bridge/src/main.rs`
- 会话 MCP 挂载：`crates/orbit-dim-bridge/src/mcp_setup.rs`
- Go 启动器：`plugins/hiq-beacon/main.go`

## 采集路径

```text
Dima event
  -> orbit-dim-bridge
  -> hiq-beacon hook (Go launcher)
  -> beacon-hooks pi-event --platform pi
  -> HIQ runtime.jsonl
```

事件映射只使用 Pi-family 公共字段：

| Dima | Beacon envelope |
|---|---|
| session created / resumed / switched | `session_start` |
| prompt submitted | `input` |
| tool execution start | `tool_call` |
| tool execution end | `tool_result` |
| turn end | `message_end`（含 assistant content 与 token usage） |
| session replaced / bridge exit | `session_shutdown` |

实际动作名由上游决定，不由 HIQ 自造。例如 `bash` 的完成事件是
`command.executed`，普通工具是 `tool.completed`；smoke 固定验证
`session.started`、`prompt.submitted`、`tool.invoked`、`command.executed`、
`token.usage`、`session.ended`。

事件写入是异步、可丢失、fail-open 的：

- 队列深度 `256`；
- 单次 `hiq-beacon hook` 超时 `2s`；
- Beacon 缺失、损坏、超时或拒绝写入只打印错误，不阻塞用户回合；
- bridge 正常退出时排空队列并写入 `session_shutdown`。

## 隔离与隐私

HIQ 不读取也不写入用户自己的 `~/.beacon`。Go 启动器同时隔离两个位置：

| 位置 | macOS | Windows |
|---|---|---|
| HIQ Beacon 根目录 | `~/Library/Application Support/HIQ/beacon` | `%LOCALAPPDATA%\HIQ\beacon` |
| runtime log | `<root>/runtime.jsonl` | `<root>\runtime.jsonl` |
| 子进程 `HOME` / `USERPROFILE` | `<root>/home` | `<root>\home` |

启动器给 `beacon` 和 `beacon-hooks` 都设置：

```text
BEACON_ENDPOINT_LOG=<HIQ runtime.jsonl>
BEACON_ENDPOINT_MODE=1
BEACON_TELEMETRY=0
HOME/USERPROFILE=<HIQ 隔离 home>
```

因此上游的 session 去重、endpoint state 和 memory store 不会与用户手动安装的
Beacon 混用。HIQ 不配置 Beacon Cloud token，不运行 `beacon mcp connect`，也不
自动安装 Claude Code / Codex hooks。采集默认只写本地 JSONL。

`beacon-memory-distill` 的上游流程包含 evaluator 联网步骤；该 skill 自身要求
在发送前向用户明确说明并取得确认。HIQ 不会在启动、会话创建或后台任务里执行
这一步。

## MCP 挂载

HIQ 不把 Beacon 工具写进 system prompt，也不写项目 `.mcp.json`。它调用 Dima
的 `session.mcp_temporary.attach`，在会话生命周期内挂载：

```json
{
  "hiq-beacon": {
    "type": "stdio",
    "command": "<HIQ>/hiq-beacon",
    "args": [],
    "env": {
      "HIQ_BEACON_BIN": "<HIQ>/beacon",
      "HIQ_BEACON_HOOKS": "<HIQ>/beacon-hooks",
      "HIQ_BEACON_HOME": "<HIQ data>/beacon",
      "HIQ_BEACON_LOG": "<HIQ data>/beacon/runtime.jsonl"
    }
  }
}
```

Go 启动器再执行上游：

```text
beacon mcp serve --transport stdio --log-path <HIQ runtime.jsonl>
```

上游 server 原样暴露 11 个工具：

`search_activity`、`summarize_activity`、`get_activity_event`、
`list_activity_filters`、`search_memory`、`get_memory`、
`get_memory_context`、`intel_lookup`、`intel_get_artifact`、`intel_check`、
`intel_check_installed`。

角色有工具白名单时：

- 明确包含任一 `beacon_*`、`mcp__beacon__<tool>`、`mcp_hiq_beacon_<tool>`、
  `mcp_beacon_<tool>` 或上述工具名，才挂载 Beacon；
- 角色的白名单没有 Beacon 能力时不挂载，避免限制角色看到完整 Beacon 工具面；
- 无角色限制的普通会话默认挂载。

这保持了会话的工具列表稳定：不会每轮增删工具定义，也不改变已有前缀。Beacon
只在会话建立时增加固定的一段工具定义，后续回合复用同一前缀。

## Skills

HIQ 内置两个上游 memory skill，原样复制到 `~/.agents/skills`：

- `beacon-memory-recall`
- `beacon-memory-distill`

来源：

```text
agent-skills/skills/beacon-memory-recall/SKILL.md
agent-skills/skills/beacon-memory-distill/SKILL.md
agent-skills/skills/beacon-memory-distill/references/lesson-quality.md
```

安装器在
`apps/orbit/crates/orbit-pi/src/bundled_skills.rs`，规则与 100x skills 相同：

- 不覆盖用户已经存在的同名 skill；
- 每个内置 skill 带 `LICENSE`、`NOTICE.md` 和 `.hiq-bundled`；
- `.hiq-bundled-skills` 根标记按 bundle revision 一次安装。

## 与 HIQ 自身记忆的关系

两者不合并，也不互相偷写：

- HIQ 的分层记忆仍在 `~/.hiq/memory`，由 `hiq-memory-mcp` 管理和按需读取；
- Beacon 的项目记忆在 HIQ 隔离的 Beacon state 下，是“从会话轨迹蒸馏并经人批准”
  的独立层；
- HIQ 默认不把 Beacon 记忆正文注入每一轮 prompt。模型通过 MCP 工具或
  `beacon-memory-recall` skill 按需召回；
- 因此增加 Beacon 不会把长期记忆变成每轮固定 token 成本。

## 构建与验证

```bash
bash scripts/fetch-beacon.sh
bash scripts/build-plugins.sh
bash scripts/beacon-smoke.sh
```

`fetch-beacon.sh` 只接受上游 `checksums.txt` 中的归档，macOS arm64 当前为：

```text
beacon_1.3.68_darwin_arm64.tar.gz
SHA256 70a3144a9477c4c3abef39322d8713518d60a9c464598b495507d3e3aa3ae606
```

Windows x64：

```text
beacon_1.3.68_windows_amd64.zip
SHA256 8572bd2a2a49c793f726e0ab66b657b02282b370fd4db180d1f285a3879fb277
```

smoke 覆盖：

- 六类 hook envelope 能写入 `runtime.jsonl`；
- 上游 MCP stdio 能完成 `initialize`、`tools/list`、`search_memory`；
- 调用者的 `HOME` 下不会出现 `.beacon`；
- 打包后的 `HIQ.app` 也能从 `Contents/Resources/bin` 找到三个二进制。

真实模型全链路验收：

```bash
HIQ_APP=dist/HIQ.app python3 scripts/beacon-e2e.py
```

它使用隔离的 Dima daemon 和 Beacon 目录，发给真实模型一个同时要求
`exec` 与 Beacon `get_memory_context` 的 prompt，并断言：

- bridge 发出 `session_start`、`input`、两次 `tool_call`、两次
  `tool_result`、`message_end`、`session_shutdown`；
- Beacon 写入 `session.started`、`prompt.submitted`、`tool.invoked`、
  `tool.completed`、`token.usage`、`session.ended`；
- 模型实际调用了 `exec` 和 `mcp_temporary_*`（Beacon MCP），不是只生成文字。
