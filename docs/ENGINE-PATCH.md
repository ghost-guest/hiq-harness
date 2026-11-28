# Codewhale 引擎补丁：缓存前缀、会话隔离与原样预热

> 状态：已应用并验证（2026-11-24）
> 组合补丁：`docs/patches/codewhale-cache-v8.patch`
> 历史补丁：`codewhale-session-affinity.patch`、
> `codewhale-cache-layout.patch`（保留作证据，新检出直接用组合补丁）
> 适用引擎：Codewhale `0.10.3`（commit `1ad8da6`）

## V8 增量（2026-11-24）：技能目录 round-robin + 工具结果 32 KiB

| 关注点 | 文件 | 作用 |
|---|---|---|
| 技能目录预算 | `crates/skills/src/lib.rs` | Codex 的 2% 窗口预算；1M 路由封顶 40,000 chars |
| 描述分配 | `crates/skills/src/lib.rs` | 移植 Codex `allocate_skill_lines` / `allocate_description_chars`：逐字符 round-robin，删掉自造的 40 字符门槛 |
| 触发词优先 | `crates/skills/src/lib.rs` | 预算再紧也先保留 `Use when:`，摘要先缩 |
| 工具结果上限 | `core/engine/context.rs` | Reasonix `MaxToolOutputBytes=32 KiB`；超出才走 Full → Summary → DiskRef |
| 压缩保留 | `crates/engine/src/compaction.rs` | Dim 的 25% 原文 / 50% 总投影 |
| 工作区边界 | `core/engine.rs` | workspace 变化重新开清单，尾部追加，不覆盖旧字节 |
| 回归 | `crates/skills/src/tests.rs`、`core/engine/tests/test_cases_02.rs`、`runtime_handoff.rs` | 204 个 skills 测试；工作区切换新开清单；技能目录不能提前闭合 envelope |

依据：Codex `ext/skills/src/render.rs:23-27/389-481`、
Reasonix `internal/runtime/agent/agent.go:39-43`、
Dim `dim-agent-capabilities/src/context_policy.rs:84-99`。
真上游实测见 `docs/HANDOFF.md` 的「缓存 V8」。

## V6 增量（2026-11-23 晚）：工具面冻结 + 只保留 reasoning 字段在场

| 关注点 | 文件 | 作用 |
|---|---|---|
| 会话级工具面冻结 | `core/engine/tool_catalog.rs` | `HIQ_TOOL_SURFACE=frozen` 时把 `defer_loading` 全清，首请求广告整份目录；整场 `tools` 字节不变 |
| 思维链不回放 | `client/chat.rs` | Custom+DeepSeek 中转：工具轮发 `reasoning_content: ""`，文本轮删字段；一手 DeepSeek 仍用 placeholder |
| 预热与真实同形 | `client/chat.rs` | sanitizer 不再只在流式路径运行，`max_tokens=1` 的预热 body 与真实请求一致 |
| 产品标识 | `client.rs` | UA 由 `Mozilla/5.0 (compatible; codewhale/...)` 改为 `hiq/<version>` |
| 回归 | `tool_catalog/tests.rs`、`client/test_cases_06.rs` | 冻结/非冻结两种工具面；presence-only 与官方 DeepSeek 两条路径 |

依据：Dim `tool_binding.rs:5-8`（分支启动即冻结工具集）、
`dim-agent-aimux/src/request.rs:924`（只有原生 continuation 才回放 trace）。
真上游实测见 `docs/HANDOFF.md` 的「缓存 V6」。

## V5.1 增量（2026-11-23）：取回直通 + 工具面按激活顺序追加

| 关注点 | 文件 | 作用 |
|---|---|---|
| 取回不自噬 | `core/engine/context.rs` | `retrieve_tool_result` 跳过批量预算的第二次截断；它自己的 `max_bytes` 已是权威，逐结果投影仍保留 3% inline 上限 |
| 激活只追加 | `core/session.rs`、`core/engine/tool_catalog.rs` | `ToolActivationCache.order` 记住首次激活顺序；出站 `tools` 的 deferred 尾段按它追加，LRU 使用不重排 |
| 请求装配 | `turn_loop/preparation.rs`、`turn_loop.rs` | 两处出站请求都走 `active_tools_for_request_ordered` |
| 回归 | `core/session.rs` tests、`tool_catalog/tests.rs`、`tests/test_cases_14.rs` | 激活顺序不被 LRU 改写；`Web`→`Git` 反向字典序仍保持字节前缀；取回结果不生成新 artifact |

真引擎探针（`scripts/probe-tool-surface.sh`）：mock 上游脚本化 `Web`→`Git`
两次 `tool_search`，抓到的 `tools` 依次是 `[…, tool_search]` →
`[…, tool_search, Web]` → `[…, tool_search, Web, Git]`，前一次始终是后一次的
字节前缀。取回探针从 7 步/3 artifact 降到 4 步/1 artifact。

## V5 增量（2026-11-23）：工具结果单轮聚合预算

| 关注点 | 文件 | 作用 |
|---|---|---|
| 单轮聚合预算 | `core/engine/context.rs`、`turn_loop.rs` | 同一 model step 的所有工具结果共享 `min(窗口 3%, 上次 input 1%)` 字符预算；按调用顺序分配，超出降 DiskRef |
| 收据下限 | `context.rs` | 320 字符（单条）/ 128×n（一批）；2k 草案在 12k 前缀下只能到 96%，与 99% 目标矛盾 |
| 归因 | `turn_loop.rs` | `tool.budget` / `tool.context` 审计事件（prefix/window/results/budget，output/context 字符数） |
| 取回工具常驻 | `core/engine/tool_catalog.rs` | `retrieve_tool_result` 不再 deferred，避免收据→`tool_search`→再取回的两次 tools 段改写 |
| 回归 | `tests/test_cases_14.rs`、`tests/test_cases_10.rs` | 预算算术、按调用顺序分配、read 直通让位聚合预算、`retrieve_tool_result` 常驻 |

真引擎实测（`scripts/probe-tool-budget.sh`）：32,514 字符的 `head -1`
只让模型看到 91 字符收据，随后直接 `retrieve_tool_result`；tools 段全程不变。
证据与命中率算术见 `docs/HANDOFF.md` V5 段。

## V4 增量（2026-11-23）：身份补齐 + 归因

| 关注点 | 文件 | 作用 |
|---|---|---|
| Custom provider 吃 `CODEWHALE_BASE_URL` | `crates/config/src/config_resolve.rs` | 让 `run-hiq.sh` 的本地代理真正生效；UA 变为 `hiq/0.1.0`，不再是 `Mozilla` |
| `session_id` / `session-id` 头 | `crates/engine/src/client/chat.rs` | 所有 OpenAI 兼容路由（含 Custom relay）同时发 body key 与 session 头；Galley 实测该头是订阅后端唯一决定变量 |
| 四层缓存归因 | `client/chat.rs`、`core/session.rs`、`core/engine/turn_loop/preparation.rs` | 每次请求记录 static/tools/session/history 四个 hash；变化时 `prefix_cache` 日志指明是哪一层，分清「本地改前缀」和「上游没命中」 |

归因来自 Reasonix `cache_shape.go`（分段 hash）和 Tianshu
`cache-diagnostic.ts`（cacheRead 下降=前缀截断）。完整证据与算术见
`docs/CACHE-RESEARCH-V4.md`。

## 0. 补丁包含的三件事

| 关注点 | 文件 | 作用 |
|---|---|---|
| 会话隔离 | `core/engine.rs`、`runtime_threads/manager.rs` | 按 Runtime thread id 注入 `x-session-affinity`，不再用常量 `hiq` |
| 前缀布局 | `client/chat.rs`、`prompts.rs` | system 拆成全局 G + 会话 S；S 作为首条 user，排在 tools 之后；工具目录稳定排序 |
| 原样预热 | `client/chat.rs`、`model_step.rs`、`session.rs` | 首轮请求前同步重放真实请求（只改 `max_tokens=1`）；失败退避重试；key 带路由 |

前两件事的详细论证见 `docs/CACHE-ARCHITECTURE.md`；原样预热的来源与
实测见 `docs/CACHE-RESEARCH-V3.md`。下面保留 affinity 的原始论证。

## 为什么必须改引擎

缓存命中率低的直接原因不是压缩，也不是 usage 统计，而是**同一个会话的请求
被 Magpie 分到不同 upstream deployment**。DeepSeek 的前缀缓存按
「模型 + 账号 + 完整字节前缀」匹配，deployment 一变，前面几万 token 全部作废。

要让 Magpie 把同一会话钉在同一个 deployment，请求必须带一个稳定的会话标识。
现有开源实现的通行做法：

- **OpenCode**：`packages/opencode/src/session/llm/request.ts` 对每个 provider
  请求发 `x-session-affinity: <sessionID>`；`provider/transform.ts` 同时发
  `prompt_cache_key = sessionID`。
- **Codex**：请求体 `prompt_cache_key` 默认取 session/thread id，并附带
  `session-id` / `thread-id` 头。
- **LiteLLM**：`router_utils/prompt_caching_cache.py` 用 canonical 前缀哈希 +
  链式 SHA-256 做 sticky deployment（TTL 300s / 1h cache 3600s）。
- **Magpie**：识别 `x-session-affinity` / `x-opencode-session`，并把
  `promptCacheKey` 转成上游 `prompt_cache_key`。

Codewhale 引擎原本只有 OpenCode provider 会发 `x-opencode-session`，而且是
**进程级 UUID**；`http_headers` 是静态配置，不支持 `${sessionId}` 模板；
`metadata` 在 `prepare_primary_turn_request()` 固定为 `None`；
`message_submit` hook 只能改用户文本，不能改出站 header/body。

因此：

- 不改引擎，最多只能让 `hiq-proxy` 用「model + 首条 user 消息」做前缀哈希。
  两个不同线程如果首条 prompt 相同，哈希就相同，Magpie 仍会把它们当成一个
  会话；新建线程的粘性还会污染旧线程。
- 真正 per-thread 的唯一可靠方案，是在引擎发出请求前注入
  **Runtime thread id**。这正是 OpenCode 已经验证过的做法。

## 补丁做了什么

补丁只有 3 处，全部是「如果调用方没有显式配置 `x-session-affinity`，就注入
当前 Runtime thread id」：

| 文件 | 位置 | 作用 |
|---|---|---|
| `crates/engine/src/core/engine.rs` | `new_admitted_with_subagent_manager()` | 引擎初始化时按 `EngineConfig.session_id` 注入，覆盖引擎级请求 |
| `crates/engine/src/core/engine.rs` | `current_runtime_route()` | 运行时重建 route 时保留 affinity |
| `crates/engine/src/runtime_threads/manager.rs` | `start_turn_with_narrowing_for_caller()` | **关键**：`route.preflight_async()` 会从 `cfg_snapshot` 重建 client，必须在这里注入，否则预检请求丢 header |
| `crates/engine/src/runtime_threads/manager.rs` | `resolved_route_for_thread()` | 覆盖 compaction / 旁路 route，按 `thread.id` 注入 |

统一用 `.entry(...).or_insert_with(...)`：

- 用户/上游显式配置了 `x-session-affinity` 时**绝不覆盖**；
- 同一线程多轮、引擎重建、预检请求都使用同一个值；
- 不同线程得到不同值。

## 应用方式（V3 组合补丁）

引擎是进程依赖，不 vendored 进本仓库。找一份 Codewhale `0.10.3` 检出：

```bash
git clone https://github.com/codewhale-hq/CodeWhale /tmp/kh/codewhale
cd /tmp/kh/codewhale
git checkout 1ad8da6
git apply /Users/mac_522/Desktop/personal-Agentharness/docs/patches/codewhale-cache-v3.patch

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
cargo build -p codewhale-cli --bin codewhale
```

组合补丁已经包含 affinity、G/T/S 布局、原样预热、Anthropic 4 断点、
`prompt_cache_key` / `session_id` 透传。不要再单独叠加旧的两个补丁，
否则会冲突。

产物：`/tmp/kh/codewhale/target/debug/codewhale`。
`scripts/run-hiq.sh` 默认就用这个路径。

## 验证

### 1. 抓包：两个线程 + 同线程第二轮

本地 capture server 记录上游收到的 header（脚本见
`docs/patches/verify-session-affinity.py`）。实测 2026-11-22：

```text
T1 第一轮 -> session_affinity = thr_1314b1981dfa42b68ca7c7492fdeaeef
T2 第一轮 -> session_affinity = thr_26efc63621e3439fba440df7364b85ba
T1 第二轮 -> session_affinity = thr_1314b1981dfa42b68ca7c7492fdeaeef
```

两个线程的首条 prompt 完全相同，affinity 仍然不同；同一线程第二轮保持不变。

### 2. 生产链路：Magpie usage

```bash
jq -c 'select(.agent=="hiq") | {t,provider,served,session,cache_read,in}' \
  ~/.config/magpie/usage.jsonl | tail -20
```

判据：

- 不同线程的 `session` 不同，且不再是常量 `"hiq"`；
- 同一线程连续多轮 `session` / `served` 不变；
- 第二轮起 `cache_read` 上升。

### 3. 缓存字节审计与真实首轮

```bash
python3 scripts/prefix-audit.py \
  --engine /tmp/kh/codewhale/target/debug/codewhale --workspaces 2 --turns 2
```

2026-11-23 实测：PASS。两个 workspace 的 system/tools hash 相同；每个
thread 第一条真实请求前都有一条 `max_tokens=1` 的原样 warm；warm 与真实
请求的 `messages` 完全相等。

真实路由（8.1k prompt）实测：

| 请求 | cached / prompt | 命中率 |
|---|---:|---:|
| warm（冷写，一次性） | 0 / 8144 | 0% |
| 首轮真实请求 | 8064 / 8144 | **99.02%** |
| 第 2 轮 | 8064 / 8275 | 97.45% |
| 第 3 轮 | 8192 / 8456 | 96.88% |
| 第 4–10 轮稳态 | 每轮 +128 | **98.39%** |

稳态差 0.6pp 的来源是固定的：DeepSeek 按 128-token 块缓存，上一轮的
尾块（≤127 token）+ 本轮新增（~150 token）必然 miss。8k 前缀下这是
算术下限；前缀涨到 16k+ 后同样新增会自然超过 99%。详见
`docs/CACHE-RESEARCH-V3.md` §3。

### 4. 自举门禁

`scripts/self-update.sh` 的第 6/7 步会直接运行上面的验证脚本；引擎一旦换成
未打补丁的构建，安装会在这一步失败，不会静默回退到常量 `hiq`。

## D4 例外说明

项目 README 原本规定「不改引擎源码」。这条补丁是**用户明确要求优先使用经过验证
的最佳方案**后接受的唯一例外，理由：

1. 不改引擎无法区分首条 prompt 相同的两个线程，这是协议层信息缺失，不是实现偷懒；
2. 补丁只增加一个 HTTP header，不改变引擎行为、协议或数据格式；
3. 来源是 OpenCode 已在生产使用的同款做法，不是自发明；
4. 补丁以文件形式保存在仓库内，可审计、可重放、可随时撤回。

除这 3 处注入外，项目仍然遵守 D4：不链接引擎 crate，不修改引擎其他源码。

---

# 补丁 2：缓存布局 G/S/H/T（2026-11-22）

> 状态：已实现，待真实长会话验收。
> 补丁文件：`docs/patches/codewhale-cache-layout.patch`
> 适用引擎：Codewhale `0.10.3`（commit `1ad8da6`），叠加在 affinity 补丁之后。

## 为什么必须改

DeepSeek 的请求顺序是 **system → tools → messages**。Codewhale 把
`## Environment` 和 `<!-- cw:ctx:route -->` 放在 system 末尾；这段只有
约 126 B，但它在 tools 之前。只要 workspace / memory / goal 一变，
后面 26.5 KB 的工具目录全部无法命中。

抓包（两个 workspace）：

```text
system=4,579 B   tools=26,569 B   整包=32,619 B
两个 workspace 的 system/tools 逐字节相同；漂移在首条 user 的 turn_meta
```

## 补丁做了什么

| 文件 | 位置 | 作用 |
|---|---|---|
| `crates/engine/src/prompts.rs` | `system_prompt_with_instruction_assembly_for_host()` | 把 `## Core Execution` 前移到紧挨宪法，保证它属于全局前缀 |
| `crates/engine/src/client/chat.rs` | `split_global_system_prefix()` | 按 session marker 把 system 切成 global / session 两段 |
| `crates/engine/src/client/chat.rs` | `build_chat_messages_with_reasoning()` | system 只发 global；session 包成 internal runtime event，作为第一条 user 消息（tools 之后） |
| `crates/engine/src/client/chat.rs` | `stable_system_prompt()` / `build_cache_warmup_request()` | 预热请求与真实请求使用同一布局 |
| `crates/engine/src/client/test_cases_04.rs` | 新增 `cache_layout_*` 测试 | 跨 workspace global hash 相同、session 块位置正确 |

切分 marker：

```text
<project_instructions
## Project Context Pack
<!-- cw:ctx:workspace -->
## User Memory
## Current Session Goal
## Skills
## Previous Session Relay
## Compact
```

## 回滚

```bash
HIQ_CACHE_LAYOUT=legacy <engine> app-server ...
```

完全恢复旧 wire 形状，不需要回退代码。

## 验证

```bash
python3 scripts/prefix-audit.py --engine /tmp/kh/codewhale/target/debug/codewhale
```

判据：

- 所有请求的 `system_hash` / `tools_hash` 相同；
- 每条请求都有 session-context 块；
- 同线程第 N+1 轮的 messages 以第 N 轮 messages 为前缀；
- 退出码 0。

`scripts/self-update.sh` 已把这一步作为第 7/8 步门禁；引擎换成未打补丁的
构建时，安装会失败，不会静默退回旧布局。
