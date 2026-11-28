# 桌面能力矩阵（每个可见控件 → 真实后端）

> 2026-11-21。原则：**界面不撒谎**。这里只写已经接通或有明确降级提示的项；
> 没接通的控件必须标明“本版本不支持”，不允许点了转圈。

## Composer / 状态栏

| 控件 | 后端路径 | 状态 |
|---|---|---|
| 发送消息 | `orbit-rpc` → `harnessd serve --compat orbit` → `Prompt` → `HttpEngine POST /v1/threads/{id}/turns` | 生效；smoke 已验证回合闭合、工具、落盘 |
| 停止 / Abort | `Abort` → `POST …/turns/{id}/interrupt` | 生效 |
| Steer / Follow-up | `Steer`/`FollowUp` → 引擎对应端点 | 生效（回合中即时注入） |
| 模型选择 | `GetAvailableModels` / `SetModel` → 引擎模型目录 | 生效；目录为空时显示空列表 |
| 思考等级 | `GetAvailableThinkingLevels` / `SetThinkingLevel` | 生效；模型无阶梯时隐藏 |
| 权限 chip（三档） | 写 `~/.orbit-pi/access.json`；harnessd 每回合 `sync_access()`，建线程写 `permission_posture` + `auto_approve`，已有线程 `PATCH` | 生效。默认 **Full access**；文件损坏回落 Supervised |
| 审批条 | 引擎 approval → harnessd `extension_ui_request` → Orbit `extension_ui_response` → `engine.respond` | 生效（Supervised 下）；Raw 形状已修 |
| 目标 chip | `GetState.goal` ← `<workspace>/.harness/goal.json` | 生效；目标进行中才显示 |
| `/goal <目标>` | `Prompt` 文本拦截 → 本地落盘 → 自动续跑 | 生效；`/goal status|pause|resume|done|clear` |
| `/resolve retry|done` | 本地拦截 → 追加 `tool.call` 收据状态 | 生效；未决副作用会先拦新回合 |
| `/sop` 编排 | `Prompt` 拦截 → `harness-orchestrate` DAG → Script 本地跑 / Agent 发真回合 | 生效；`/sop status|run|approve <id>|reject <id>|reset`，状态落 `.harness/sop-run.json` |
| 上下文用量 | `GetSessionStats` ← usage 事件 | 生效；无 usage 时显示 0/未知 |
| 手动压缩 | `Compact` → `thread/compact` | 生效；无线程时明确提示 |

## 侧栏 / 会话

| 控件 | 后端路径 | 状态 |
|---|---|---|
| 新建任务 | `NewSession` → 新 harnessd 子进程 + 新线程 | 生效 |
| 切换会话 | `SwitchSession` → 按 session file 的 threadId `thread/resume` | 生效；smoke 验证切回历史完整 |
| 会话列表 | 扫 `~/.orbit-pi/sessions`（`HARNESS_SESSIONS_DIR` 可覆盖） | 生效 |
| 删除/归档 | Orbit 本地文件操作 | 生效 |
| 分叉 | `Fork` → 引擎 `thread/fork` | 生效 |
| Clone session | `CloneSession` | 本地空回复；**未实现**，不应宣传 |
| Rewind | `GetEntries` / `GetForkMessages` + 引擎 | 部分生效；依赖引擎条目 |

## 设置 / 扩展

| 控件 | 后端路径 | 状态 |
|---|---|---|
| Provider / 模型 | 引擎配置 + `Auth*` | 生效 |
| MCP | `~/.hiq/mcp-codegraph.json` / Orbit 设置页 | 列表可见；“测试/重连”是否真正探活取决于配置 |
| Go 插件 | `HARNESSD_PLUGINS` → 每个 harnessd 子进程 `--plugin` | 生效；smoke 断言 `turn.start/turn.end`，坏插件启动即失败 |
| 自动标题 / 建议 / 子代理 | Orbit bundled JS extensions | **未迁入 harnessd**；界面上对应入口可能显示默认值，不能算生效 |
| 自动更新（Orbit 自带） | Orbit updater | 本项目禁用/不依赖；改用 `scripts/self-update.sh` |

## 不可见但真实生效的层

| 层 | 证据 |
|---|---|
| L0 日志 | `timebus.ndjson` + `harnessd replay`；组提交/uncertain 阻塞有单测 |
| L1 循环 | 引擎回合 + `drain_async_events`；末轮禁工具由引擎处理 |
| L2 守卫 | `guard-safety` Go 插件 + 内置 guard；反向用例在 `crates/harnessd` |
| L3 上下文 | usage → cache guard → 自动/手动 compact；工具结果三段式由**引擎原生**承担：`purge` 的 `offload` 把大结果换成检索句柄，`retrieve_tool_result` 按 metadata/summary/lines/query/bytes 取回（`/tmp/kh/codewhale/crates/engine/src/purge.rs`、`tools/tool_result_retrieval.rs`） |
| L4 记忆 | `<workspace>/.harness/memory.json` 召回进 system prompt；smoke 已验证 |
| L5 持久 | 未决 receipt 拦截 + `/resolve`；session JSONL 重启可读 |
| L6 编排 | 桌面 composer `/sop`：`<workspace>/.harness/sop.json` → DAG；Script/PreviewBuild 本地执行，Agent 走真实回合，HumanGate 等 `/sop approve|reject`；CLI `harness sop` 仍在 |
| L7 扩展 | Go 插件进程边界；deny 可见，崩溃隔离 |

## 身份标识

- 引擎自身（codewhale）硬编码 `Mozilla`，不是 curl。
- 所有出站模型请求经 `hiq-proxy`，`User-Agent: hiq/0.1.0`。
- 判据只看 `hiq-proxy` 的 `/__hiq/health.requests` 与 `proxy.log`，不看 Magpie 最新行。
