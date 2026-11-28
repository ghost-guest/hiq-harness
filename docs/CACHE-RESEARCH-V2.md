# Prompt Cache 深度调研 V2

> 更新（2026-11-23）：本文 §2.2 / §4.1 的「预热只到 S、追加固定尾巴」
> 已被 `docs/CACHE-RESEARCH-V3.md` 修正。V3 采用 Octet / pi 的 exact-replay
> 契约：预热重放真实请求，只改 `max_tokens`，不删当前 user turn、不追加
> synthetic tail。其余结论仍然有效。

> 目标：从 harness / 内核出发，把 DeepSeek 类模型的首轮与稳态命中率做到平均 99%，
> 不依赖 Magpie，也不把“换上游”当作方案。
>
> 调研范围：`ghost-guest` 的 689 个 Stars 全量、568 个仓库文件树、约 30 个高分仓库的
> 100+ 关键文件；其中 20 个实现做了逐行精读。原始证据在
> `/tmp/hiq-cache-research-20261122/`，索引在 `docs/research/CACHE-RESEARCH-MATRIX.md`。

## 0. 结论先行

1. **缓存是按“前缀字节 + 路由命名空间”匹配的。**
   相同 `prompt_cache_key` 下，第二请求只改尾部，实测命中 91%–99%；
   换一个 key，命中直接归零（`A3=0%`）。
2. **首轮 0% 不是模型不支持，而是首轮之前没有同 key 的请求。**
   同 key 先发一个 warm 请求，真实首轮立刻命中：短 prompt `768/775 = 99.1%`。
3. **warm 必须复刻真实请求的 `tools`、`tool_choice`、`reasoning_effort`。**
   单变量实测：
   - 只改 `max_tokens`：命中不受影响；
   - 改 `tool_choice=none → auto`：provider 追加工具前言，命中从 89% 掉到 62%；
   - 改 `reasoning_effort=off → high`：前缀整体变化，命中 **0%**；
   - warm 与 real 都用 `auto + high`：`1024/1033 = 99.1%`。
4. **99% 的算术来自“稳定前缀远大于新增尾巴”，不是每个请求都 100%。**
   Provider 按 128 token 块命中；短 prompt 的块对齐损失会显示成 89%–91%。
   真实 harness 的 `system + tools + session` 约 8–12k tokens，新增 user turn 通常
   20–80 tokens，稳态自然落在 99% 以上。
5. **压缩、reasoning replay、tool result 投影必须字节冻结。**
   任何“历史中间某条消息被重写”都会让从该点开始的后缀全部 miss；这类 bug
   比模型侧缓存策略更常见。

## 1. 证据分级

调研里必须区分“真实 usage 证明”与“只有单元测试/模拟”的项目，否则会把理想实现
当成已验证事实。

| 级别 | 含义 | 代表项目 |
|---|---|---|
| A：真实流量/真机 | 有 provider 返回的 cache_read 数字 | Galley、K-brain、Octet、Caveman、Reasonix、hiQ |
| B：端到端测试但用假 provider | 请求字节与缓存期望被断言 | Penguin Harness、OpenVetta、Pi、LiteLLM、CLIProxyAPI |
| C：只做布局/观测 | 不证明命中，只保证前缀不漂移 | LiveAgent、OpenHuman、Tianshu、CometixCode |

本方案只把 A 级结论写成“保证”，B 级写成“设计依据”，C 级写成“审计手段”。

## 2. 关键机制与最佳实现

### 2.1 请求布局：G / T / S / H / D

| 层 | 内容 | 不变量 | 来源 |
|---|---|---|---|
| G | 全局宪法、core execution | 跨项目、跨会话字节一致 | DeepSeek Harness `2026-07-07-session-prefix.md` |
| T | 工具目录 | 顺序稳定，只允许尾部追加 | Reasonix `benchmarks/tool-surface-cache/README.md` |
| S | workspace/route/memory/goal | 会话创建时冻结 | OpenVetta `prompt-cache-layout.ts` |
| H | 历史 | 只追加，不改写 | Penguin Harness `prompt-cache-invariants.test.ts` |
| D | turn meta / context update | 永远在最后 | Mistermorph `feat_20260926_prompt_cache_history_refactor.md` |

Penguin Harness 的不变量最严格：**每个请求必须是上一个请求的字节扩展**。
本项目把它落成 `H` 的回归测试，而不是靠 review 记忆。

### 2.2 首轮预热：必须同 key、同参数

Pi / Lexora 的 warm 实现给出了完整生命周期：

- `packages/ai/src/cache-warming.ts`：只在 TTL 的 90% 之后刷新，至少留 10 秒；
- `packages/coding-agent/src/core/cache-warmer.ts`：重放 exact request，只改 output cap；
- `useLexora__Lexora/.../cacheWarming.spec.ts`：模型切换、禁用、abort、deadline、
  unsupported、uneconomic 都必须停止 warm，且 warm usage 单独记账；
- Vercel fx `cache_warmer.zig`：warm 失败或“写缓存而不是读缓存”就停止，不反复烧钱；
- Caveman `cache_warm.go`：`ttl*9/10` 且 `ttl-10s`，warm 结果为 `missed` 时停止。

**本项目的关键修正**：Codewhale 原有 `build_cache_warmup_request()` 强制
`tool_choice=none`、`reasoning_effort=off`。今天实测证明这会 warm 到另一个前缀，
真实请求命中 0%。补丁改为保留真实请求的这两个字段，只把 `max_tokens` 改成 1。

### 2.3 缓存身份：一个 key，多种传输

| Provider 形态 | 有效字段 | 证据 |
|---|---|---|
| OpenAI 兼容 / 自定义网关 | body `prompt_cache_key` | 本次实测；Sub2API `openai_compat_prompt_cache_key_test.go` |
| ChatGPT 订阅后端 | header `session_id`（与 body key 同值） | Galley issue 08：无头 1/6，有头 6/6 |
| Codex | `prompt_cache_key` + `session-id`/`thread-id` | Codex `prompt_cache_key.rs` |
| DeepSeek 官方 | 自动前缀缓存，不发未知字段 | DeepSeek Harness session-prefix 笔记 |
| Anthropic | 最多 4 个 `cache_control` 断点 | cc-switch `cache_injector.rs`、AxonHub `ensure_cache_control_test.go` |

因此 harness 内部只维护一个 **session 级 key**，由 wire builder 按 provider
能力决定放 body 还是 header；代理只做镜像，不再自己造 key。

### 2.4 前缀形状与 miss 归因

- Reasonix `cache_shape.go`：分段 hash，区分头部插入与尾部追加；
- Tianshu `cache-diagnostic.ts`：`first_turn / prefix_drift / prefix_truncation /
  compaction / tool_surface / reasoning_replay`；
- Chord `expectations.go`：用 request shape 判断 prefix divergence，
  并区分 `local_rewrite / append / suspected_provider_miss / unknown`；
- LiveAgent `prefixCacheShape.ts`：诊断工具**不能排序**工具列表，
  顺序变化就是真实失效；`cacheKey`、TTL、断点策略也必须入 hash；
- LiteLLM `prompt_caching_cache.py`：对 canonical prefix 做链式 SHA-256，
  并剥离 `cache_control` 标记后再算 key，避免“注入断点”自己改变 key。

本项目采用同样的分段 hash，并把 `cache_key` 纳入 `cacheControlHash`。

### 2.5 工具面：尾部追加免费，头部插入昂贵

Reasonix 的 tool-surface benchmark 结论：

- 在工具数组尾部追加：前缀不变，命中保留；
- 在头部插入或原地改 schema：整段 T 失效；
- MCP 动态工具如果 eager 注入到头部，会在会话中途一次性击穿 26–31KB 工具目录。

落点：内建工具稳定排序在前，动态工具只允许尾部追加；MCP 优先走“发现后激活”，
不进入 eager prefix。

### 2.6 压缩：预压缩、单调、复用前缀

- OpenVetta `compaction-prefire-cache.ts`：在窗口将满前预生成摘要，命中则直接取用；
- Waveloom `compaction.go`：单调压缩，不反复 fold；
- cc-switch `codex_compaction.rs`：压缩请求保留工具定义；
- Kiso `0047-prefix-complete-execution.md`：持久日志是唯一事实，恢复后的 projection
  必须字节稳定。

落点：压缩摘要请求复用原 `system + tools + history`，只在尾部追加摘要指令；
压缩后新前缀至少保持一个 TTL，不做“每轮再压一次”。

### 2.7 观测：不要只报一个总命中率

必须分开：

| 指标 | 定义 | 目标 |
|---|---|---|
| cold | 每会话第 1 轮 | ≥ 99%（预热后，长前缀） |
| steady | 第 2 轮起 | ≥ 99% |
| aggregate | `Σ cache_read / Σ(cache_read+miss)` | ≥ 99% |
| TTFH | 首次命中所需轮数 | 1 |

`hit = cache_read / (cache_read + miss)`。Magpie `usage.jsonl` 的 `in` 是
uncached miss，不是总 prompt；这一点在早期统计里被算错过。

## 3. 本次实测记录

环境：本地 OpenAI 兼容路由，`auto/deepseek-v4.1-flash`，`max_tokens=1`，
system + tools + session 约 700–1000 tokens。

| 实验 | 请求序列 | 结果 |
|---|---|---|
| A 同 key | tail1 → tail2 | `768/841 = 91.3%` |
| A 换 key | tail3 | `0%` |
| B 无 key | 两次 | `256/842 = 30.4%`（仅全局部分） |
| C warm→real | 同 key | `768/840 = 91.1%` |
| E 完全相同 | 同 key | `768/841 = 91.3%` |
| F 改 max_tokens | warm 1 → real 256 | 命中不变 |
| F 改 tool_choice | none → auto | `640/1033 = 62.0%` |
| F 改 effort | off → high | `0%` |
| I 同参数 warm | high + auto，1 → 256 | `768/775 = **99.1%**` |

结论：

- 首轮命中可以用 **同 key 同步预热**拿到；
- 预热必须发生在真实请求之前，后台并发会输掉竞态；
- 99% 不是“每个 token 都命中”，而是“只有新增 user turn 不命中”；
- 前缀越长，越接近 99%；短前缀的块对齐损失不可避免。

## 4. 本项目落点

### 4.1 引擎

- `Session.cache_warm_attempted`：每会话只 warm 一次；
- `model_step.rs`：首个真实请求前同步 warm，20s 超时，失败不阻塞；
- `build_cache_warmup_request()`：保留 `tool_choice` / `reasoning_effort` /
  `temperature` / `top_p` / `metadata`，只改 `max_tokens=1`；
- `attach_cache_identity()`：`sha256(session.id)[..32]` → `hiq-<32hex>`，
  写入 `metadata.hiq_prompt_cache_key`；
- Chat：`prompt_cache_key` body；Codex/ChatGPT：额外 `session_id`/`session-id` 头；
- Responses：同样的 body 字段与 header 镜像；
- 回滚：`HIQ_CACHE_PREWARM=off`、`HIQ_PROMPT_CACHE_KEY=off`。

### 4.2 代理

- 只把 harness 已给出的 `prompt_cache_key` 镜像到 `session_id`/`session-id`；
- 没有显式 key 时不发明 key；
- 派生 affinity 截断到 64 字符；
- `HIQ_MIRROR_SESSION_HEADER=off` 可关闭镜像。

### 4.3 门禁

- `cacheguard` 的稳态目标从 90% 提到 99%；98% 仍低于目标，冻结而不是压缩；
- 字节审计断言：跨 workspace 的 G/T hash 相同；同线程历史只追加；
- 真实长会话 30 轮 + 工具调用，统计 cold/steady/aggregate/TTFH。

## 5. 仍未证明/待验证

1. DeepSeek 官方直连对未知 body 字段的容忍度——默认已按 host 关闭 body key，
   但需要一次官方 key 的真机确认。
2. Anthropic Messages 的 4 断点注入尚未落到 Codewhale 的 Anthropic wire；
   当前优先保证 Chat/Responses（DeepSeek 主路径）。
3. 多 provider 并发时，同一 session 切模型会让 key 与前缀同时变化；
   设计上要求“每会话冻结 model/effort”，但 UI 仍允许切换，需在切换时显式新开
   session 或接受一次 full miss。
4. 压缩后的新前缀 TTL 与再次预热策略，需要长会话实测确定阈值。

## 6. 来源清单（精读）

- Reasonix：`internal/runtime/agent/cache_shape.go`、`cachehit_e2e_test.go`、
  `benchmarks/tool-surface-cache/README.md`
- OpenVetta：`packages/runtime-core/src/kernel/prompt-cache-layout.ts`、ADR 0081
- Penguin Harness：`packages/core/test/prompt-cache-invariants.test.ts`
- Pi：`packages/ai/src/cache-warming.ts`、`packages/coding-agent/src/core/cache-warmer.ts`
- Lexora：`cacheWarming.spec.ts`、`getBuddyCacheWarmingStatus.ts`
- Octet：`docs/native-cache.md`、`docs/cache-warming.md`、`CACHE_AUDIT.md`
- K-brain：`docs/prompt-cache-stability.md`、`internal/ai/cache_policy.go`
- Tianshu：`src/prompt/cache-diagnostic.ts`
- Claude Code：`promptCacheBreakDetection.ts`、`cachedMicrocompact.ts`
- Vercel fx：`cache_warming.zig`、`cache_warmer.zig`、`PromptCache.tla`
- Chord：`internal/agent/promptcache/expectations.go`
- Caveman：`proxy/internal/gateway/cache_warm.go`、`cache_prefix_invariant_test.go`
- cc-switch：`proxy/cache_injector.rs`、`codex_compaction.rs`
- Codex：`core/tests/suite/prompt_cache_key.rs`
- OpenCode：`packages/ai/src/cache-policy.ts`、`tool-history.ts`
- DeepSeek Harness：`2026-07-07-session-prefix.md`
- hiQ：`internal/agent/cache_shape.go`、`cacheprefix_guard_test.go`
- Mistermorph：`feat_20260926_prompt_cache_history_refactor.md`
- Kiso：`docs/adrs/0047-prefix-complete-execution.md`
- Galley：`.scratch/chatgpt-siwc/issues/08-session-id-header-for-prompt-cache.md`
- Sub2API：`openai_compat_prompt_cache_key_test.go`
- LiteLLM：`router_utils/prompt_caching_cache.py`
- AxonHub：`llm/transformer/anthropic/ensure_cache_control_test.go`
- LiveAgent：`crates/agent-gui/src/lib/debug/prefixCacheShape.ts`
- OpenHuman：`observability/cache_layout.rs`
- CometixCode：`src/utils/tool_schema_cache.rs`
- Rebon：`scripts/cache_anomalies.py`
- TokenEconomizer / Prime Agent：README（工具裁剪与上下文经济性）
