# 缓存架构：G / S / H / T 四层前缀

> 状态：方案定稿，进入引擎补丁实施。
> 调研全量清单：`docs/research/CACHE-RESEARCH-MATRIX.md`（689 Stars → 468 候选 → 20 精读）。
> 基线数据：`~/.config/magpie/usage.jsonl`，`agent == "hiq"`，截至 2026-11-22。

## 0. 结论先行

当前不是“模型不会缓存”，而是**请求布局把可共享的 31KB 前缀放在了会漂移的字节后面**。

抓包实测（Codewhale 0.10.3，deepseek-v4.1-flash，两个不同 workspace）：

| 请求 | system | tools | 整包 | 说明 |
|---|---:|---:|---:|---|
| T1 首轮（workspace A） | 4,579 B | 26,569 B | 32,619 B | system/tools 占 **95.5%** |
| T2 首轮（workspace B） | 4,579 B | 26,569 B | 32,620 B | system/tools **逐字节相同** |
| 同线程第二轮 | 不变 | 不变 | 33,189 B | 历史严格追加，前缀完整保留 |

漂移点只有一处：首条 user 消息里的
`Current workspace: .../work-a` 与 `.../work-b`。

但 system 末尾还挂着 `## Environment` 和 `<!-- cw:ctx:route -->`（约 126B）。
DeepSeek 的 prompt 顺序是 **system → tools → messages**；system 任何一个字节变化，
后面的 26.5KB 工具目录全部作废。所以现在的结构是：

```text
[system: 全局宪法 + 会话环境] [tools: 26.5KB] [history]
                              ^ 环境一变，工具缓存一起丢
```

## 1. 基线：55.7% 不是一个数，而是三种会话混在一起

| 分组 | 请求 | token | 命中率 |
|---|---:|---:|---:|
| 全部 | 233 | 3.57M | 55.70% |
| 旧会话 `session=None` | 174 | 1.40M | 54.56% |
| 旧会话 `session="hiq"` | 17 | 177K | 56.77% |
| 新 per-thread 会话（6 轮） | 6 | 100K | 81.55%（后续轮 95.27%） |
| 新 per-thread 会话（3 轮） | 多个 | - | 97–98%（后续轮 98.3–98.4%） |
| 每个会话首轮 | - | 8.0% 总 token | 16.01% |

三条结论：

1. **同线程稳态已经 98–99%**，不是主要矛盾。
2. 旧会话被 `served` 在 `deepseek-v4.1-flash-1017` / `deepseek-flash` 之间切换击穿；
   affinity 已修，但旧数据仍在分母里。
3. 新会话首轮只有 16%，因为全局前缀没有被真正共享；首轮 token 占 8%，
   即使后续 99%，总均值也会被拉到 92% 左右。**要平均 99%，首轮必须命中。**

## 2. 目标与非目标

目标：

- 稳态 ≥ 99%；**首轮**通过同 key 预热命中 `G+T+S`（长前缀实测 99.1%）。
- 跨项目、跨线程共享同一段 `system + tools` 字节。
- 任一 miss 可归因到 `system` / `tools` / `session` / `history` / `compaction`。
- 不依赖换上游、切 provider、依赖上游特殊能力。

口径修正（2026-11-22 实测）：

- 上游缓存是 **session/affinity 命名空间级**的；新 key 的首轮不可能靠“全局
  system 相同”自动命中。
- 首轮命中必须依赖 **同 key、同 `tool_choice`、同 `reasoning_effort`** 的
  prewarm；只改 `max_tokens` 不影响命中。
- 99% 是“稳定前缀远大于新增 user tail”的结果；短 prompt 会因 128-token
  块对齐落在 89–91%，这是算术，不是失效。

非目标：

- 不改 DeepSeek 服务端行为，不做“规避上游”。
- 不为命中率牺牲工具能力（不删工具、不砍历史）。
- 不重写压缩算法；沿用 Codewhale 现有 compaction，只保证它不频繁击穿前缀。

## 3. 采用的开源方案

完整矩阵见 `docs/research/CACHE-RESEARCH-MATRIX.md`。直接采用：

| 机制 | 来源 | 本项目落点 |
|---|---|---|
| request-only session prefix 放在 system 之后、history 之前 | DeepSeek Harness `2026-07-07-session-prefix.md` | S 层作为首条 user runtime block |
| 稳定工具在前、contextual 工具在后；尾部追加不损前缀 | Reasonix `benchmarks/tool-surface-cache` | 工具目录排序 + 不中途插入 |
| prefix shape 分段 hash + miss 归因 | Reasonix `cache_shape.go` / Tianshu `cache-diagnostic.ts` | 审计脚本 + 引擎 trace |
| 单调压缩、每消息只决策一次 | Waveloom `compaction.go` | 沿用引擎，禁止每轮 prune |
| 冷启动按 TTL 预热 | Pi `cache-warming.ts` | harnessd 启动预热 G+T |
| 真实多轮命中审计 | OpenHuman `harness-cache-audit.mjs` | `scripts/cache-audit.py` |
| 会话级 affinity | OpenCode / Codex | 已实现，仅作隔离兜底 |

## 4. 架构

### 4.1 线上字节顺序

```text
┌──────────────────────────────────────────────────────────────┐
│ G  global system     宪法 + 语言/输出纪律 + core execution    │  跨项目、跨会话字节一致
├──────────────────────────────────────────────────────────────┤
│ T  tool catalog      基础工具 schema，按 name 稳定排序        │  不随会话变化；MCP 走发现，不进 eager prefix
├──────────────────────────────────────────────────────────────┤
│ S  session prefix    environment / route / memory / goal /    │  会话创建时冻结；所有会话同机同配置时也一致
│                      skills / project instructions            │
├──────────────────────────────────────────────────────────────┤
│ H  history           user / assistant / tool_call / result    │  只追加，不改写
├──────────────────────────────────────────────────────────────┤
│ D  dynamic tail      turn_meta / context_update / 当前进度    │  每轮重新派生，只动尾部
└──────────────────────────────────────────────────────────────┘
```

关键点：**S 必须在 T 之后**。S 里任何一项变化（workspace、memory、goal）只影响
S 之后的字节，不会连带作废 26.5KB 工具目录。

### 4.2 四层不变量

1. `G` 不含 cwd、日期、项目名、AGENTS.md、skills、memory、goal、handoff。
2. `T` 顺序固定；只允许在尾部追加；绝不头部插入或原地改 schema。
3. `S` 每会话只生成一次，之后冻结；变化只能通过新 user turn 的 `<context_update>`。
4. `H` 只追加；唯一允许的改写是低频 compaction fold，且 fold 后新前缀必须长期稳定。
5. `D` 只放动态状态，且永远在最后。
6. 模型 / effort / deployment 每会话固定；中途不切。

### 4.3 冷启动

首轮要命中，必须有一个**同 key 的 warm 请求先写入前缀**。做法沿用 Pi / fx：

- 用 `model + 全局 system + tool catalog` 的哈希派生稳定 key
  （`hiq-<32hex>`），让不同线程/workspace 共享同一段 G+T；
- 首个真实请求前，同步发一次 **原样重放** 的 warm：
  `request.clone()`，messages 包含当前 user turn，system/tools/history
  全部不动，只把 Chat 的 `max_tokens` 改成 1；
- warm 与真实请求共享 `tool_choice` / `reasoning_effort` / `temperature` /
  `top_p` / `metadata`，不追加合成尾巴；
- warm 失败或超时（20s）不影响主流程，只记一条 debug；
- 失败后 60s 退避再试；成功后每会话只在 TTL 90% 或 key/路由变化时
  重新 warm；`HIQ_CACHE_PREWARM=off` 可回滚。

实测：同 key warm 后，真实首轮 `768/775 = 99.1%`；改 `tool_choice` 或
`reasoning_effort` 则命中 0%。因此“启动时只预热 G+T”是不够的，必须预热到 S；
而 S 之后的当前 user turn 也必须原样重放，否则长任务首轮仍会 miss 掉任务正文。
来源：Octet `cache_warmer.rs`（"No synthetic user suffix"）、pi
`cache-warming.ts`（exactly as it was sent）。

DeepSeek 的缓存 TTL 按 Reasonix `cache_policy.go` 为 24h；一次 warm 可覆盖当天
同一 key 的后续请求。跨 thread 共享的前提是 key 与前缀字节都相同；key 已按
prefix 派生，所以新线程的 G+T 也能复用旧线程写入的块。

## 5. Codewhale 落点

引擎是外部进程，补丁以文件形式保存在 `docs/patches/`，可审计、可回滚。

### 5.1 补丁 1：core execution 前移

`crates/engine/src/prompts.rs` 当前顺序：

```text
constitution → locale preamble → project pack → translation → core execution → world_state
```

改为：

```text
constitution → core execution → locale preamble → project pack → translation → world_state
```

这样 `G` 至少包含宪法 + core execution，且 `## Core Execution` 可作为切分标记。

### 5.2 补丁 2：按全局/会话切分 system

`crates/engine/src/client/chat.rs`：

- 给 `split_system_layers()` 增加 `## Core Execution` 标记；
- 新增 `split_global_system_prefix()`：
  - 全局层：`Global system prefix` + `Core execution`
  - 会话层：其余全部（environment / route / memory / goal / skills / project pack / relay）
- `build_chat_messages_with_reasoning()`：
  - `role=system` 只发全局层；
  - 会话层包成
    `<codewhale:runtime_event kind="session_context" visibility="internal">…</codewhale:runtime_event>`
    作为**第一条 user 消息**，排在 tools 之后、历史之前。

对应 DeepSeek Harness 的 `EpochHeader.messagePrefix`，但用 user-role 承载，
兼容性更好（OpenAI / DeepSeek / 大多数兼容网关都接受连续 user 消息）。

### 5.3 回滚开关

环境变量 `HIQ_CACHE_LAYOUT=legacy` 时完全走旧路径（system 内联全部层）。
补丁本身不改变任何持久化数据，回滚只需重启引擎。

### 5.4 诊断

每次请求在 `tracing::debug!` 输出：

```text
cache_layout global=<sha12> tools=<sha12> session=<sha12> history=<count> mode=split|legacy
```

配合 `scripts/prefix-audit.py` 做字节级回归：

- 同线程第 i+1 次请求的 `system+tools+session+messages[..i]` 必须是第 i 次请求的完整前缀；
- 不同 workspace 的 `system` 与 `tools` hash 必须相同；
- 改变 memory / goal 只允许 `session` hash 变化，`global` / `tools` 不变。

## 6. 指标

不要只报一个总命中率。固定三组：

| 指标 | 定义 | 目标 |
|---|---|---|
| cold | 每个会话第 1 轮 | ≥ 99%（原样重放预热后；短前缀按块对齐单独注明） |
| steady | 每个会话第 2 轮起 | ≥ 99% |
| aggregate | `Σcache_read / Σ(cache_read+miss)` | ≥ 99%（长会话样本） |
| TTFH | 首次命中所需轮数 | 1 |

统计口径：

- `hit = cache_read / (cache_read + miss)`；
- 分开统计 `session=None` / 旧常量 `hiq` / per-thread 会话；
- 按 `served` 分组，确认没有 deployment 漂移；
- 排除首轮时单独标注，不能只报排除后的数。

## 7. 验证顺序

1. 单元测试：`cargo test -p codewhale-engine client::chat`（在引擎检出内）。
2. 字节审计：`python3 scripts/prefix-audit.py`，断言跨 workspace 的 `global/tools` 相同。
3. 引擎重建：`cargo build -p codewhale-cli --bin codewhale`。
4. 真实短会话：3 个 workspace × 5 轮，读 `usage.jsonl`，确认首轮命中 `G+T+S`
   （长前缀目标 ≥ 99%；短前缀按块对齐单独注明）。
5. 真实长会话：单会话 30 轮 + 工具调用，确认稳态 ≥ 99%。
6. 桌面自测：`bash scripts/self-update.sh` → `bash scripts/smoke-app.sh` → 手动发 3 轮。

## 8. 风险与边界

- **locale preamble / translation** 仍在 `G` 内，切换语言或翻译开关会击穿一次全局前缀；
  这是低频显式操作，记录为 `session_config_change`，不做额外处理。
- **MCP / 动态工具** 如果进入 eager tool catalog，会破坏 `T`；必须走工具发现或尾部追加。
- **compaction** 仍会一次性放弃旧前缀；只允许在高水位触发，且 fold 后必须稳定。
- **旧会话** 的前缀已经破碎，无法追回；迁移策略是新会话走新布局，旧会话只做诊断。

## 9. 结果记录

实施后在本节追加：

- 字节审计输出（global/tools hash、跨 workspace 对比）；
- 真实 `usage.jsonl` 的 cold / steady / aggregate；
- 桌面自测截图或日志路径；
- 如果未达标，逐条列出 miss 归因，不允许用“上游问题”一句话带过。
