# Prompt Cache 调研 V3：为什么预热必须「原样重放」

> 本文修正 V2 §2.2 / §4.1 的一处设计错误：上一版预热请求丢掉了当前
> user turn，并追加固定尾巴 `请只回复 OK`。这能保住 G/T/S/H，但保不住
> 首轮里真正占 token 的任务正文，也违反了两个 A 级项目的重放契约。

## 0. 结论

1. **首轮预热必须重放真实请求本身，只改 `max_tokens`。**
   不能追加 synthetic tail，不能删掉最新 user turn，不能改
   `tool_choice` / `reasoning_effort` / `thinking`。
2. **预热失败要重试，但不能每轮重试。**
   失败后 60s 退避，下一轮再试；成功后才按 TTL 90% 刷新。
3. **预热身份要带路由。**
   `prompt_cache_key` 只描述可共享字节；warm 的本地账本还必须带
   provider + base_url，因为缓存命名空间按上游账号/端点隔离。
4. **99% 不是每个请求 100%。**
   稳态上限由「本轮新增字节 / 当前前缀」决定。工具结果 6k token、
   前缀 8k 时，那一轮就是 ~57%；要平均 99%，必须同时压低工具结果
   投影，而不是只优化首轮。

## 1. 证据：两个 A 级项目的重放契约

### 1.1 Octet（`skaft-software/octet`，A 级，真实 usage）

`crates/octet-agent/src/cache_warmer.rs` 在派发 warm 时只做一处语义修改：

```rust
let mut request = run.request.clone();
// The ONLY semantic request change. No synthetic user suffix,
// assistant cache boundary, tool choice, or thinking change.
request.max_output_tokens = Some(1);
```

这段注释直接否定了上一版的 synthetic tail。Octet 还把 warm 的请求快照
放在真实请求的生命周期里（`CacheWarmRequest` / `ActiveRun`），模型或
消息变化时 `isCurrent()` 为 false，立即取消，不拿旧快照继续烧钱。

### 1.2 pi（`earendil-works/pi`，A/B 级）

`packages/coding-agent/src/core/cache-warmer.ts`：

> The request whose prompt cache entry should be kept warm, **exactly as it
> was sent**.

`packages/ai/src/cache-warming.ts` 的 `getCacheWarmingRequestOptions()`：

```ts
return { ...options, maxTokens: 1, disableContinuation: true, maxRetries: 0, signal };
```

同一文件还给出两个约束：

- `getCacheWarmingDelayMs()`：TTL 的 90%，且至少留 10s；
- `isCacheWarmingReplayable()`：Anthropic 的 budget-based thinking 由
  `max_tokens` 派生 `budget_tokens`，这类请求**不能**用 1-token 重放。

### 1.3 与本项目的关系

| 约束 | 上一版 | V3 |
|---|---|---|
| 最新 user turn | 删除，换固定尾巴 | 原样保留 |
| 当前 session relay | 从 S 中删掉 | 原样保留（真实请求也带） |
| `tool_choice` / `reasoning_effort` | 已保留 | 已保留 |
| `max_tokens` | Chat 改 1 | Chat 改 1 |
| 失败处理 | 每会话只试一次 | 60s 退避后重试 |
| warm 账本 key | 仅 prefix key | prefix key + provider + base_url |
| 非 Chat wire | 保留真实 cap + 固定尾巴 | 不变（Anthropic thinking 不可安全重放） |

## 2. 为什么「原样重放」对首轮更重要

设真实首轮 prompt 为 `P = G + T + S + H + U`，其中 `U` 是当前任务。

上一版 warm：`G + T + S + H + tail`。
它能命中的只有 `G + T + S + H`；真实请求里的 `U` 仍然全 miss。

原样重放：`G + T + S + H + U`（只把 `max_tokens` 改 1）。
真实请求与 warm 的 prompt 字节完全相同，首轮能把 `U` 也读成 cache hit。

对短任务（`U` 只有 7 token），两者都受 128-token 块对齐限制，差别很小；
对贴日志、贴报错、贴文件的长任务（`U` 几千 token），差别是 90% 与 99%
的差别。用户的首轮经常正是后者。

成本上两者等价：warm 的 miss 就是真实请求本来要付的 miss；原样重放
只是把这段 prefill 提前到 warm，真实请求改为 cache read。多出来的是
一次额外往返和 1 个 output token。

## 3. 稳态 99% 的算术上限

设稳定前缀 `B`，每轮新增 `n` 个 token，共 `N` 轮，忽略块对齐：

```text
aggregate_hit ≈ 1 - N·n / (N·B + n·N(N+1)/2)
             = 1 - n / (B + n·(N+1)/2)
```

| B | n | N=10 | N=30 |
|---:|---:|---:|---:|
| 8,000 | 600 | 94.5% | 96.5% |
| 8,000 | 170 | 98.3% | 99.0% |
| 32,000 | 600 | 98.5% | 98.9% |
| 32,000 | 170 | 99.5% | 99.7% |

结论：

- 首轮靠原样重放可以接近 100%，这是把「平均」拉过 99% 的最快一步；
- 稳态要稳定 ≥99%，每轮新增必须压到前缀的 ~1% 以内；
- 工具结果是最大的 `n`。一个 4k-token 的 `cargo test` 输出会单独把
  那一轮打到 60% 以下，并且此后每轮都作为历史存在（已缓存，不再重复
  miss），但那一轮的 miss 仍进分母；
- 因此后续优化重点不是再调 key，而是 **tool result 的三段式投影**
  （Full → Summary → DiskRef，AGENTS.md L3）与「同一批工具结果只在
  完成后插入一次」。

## 4. 对实现的落点

引擎补丁 `codewhale-cache-warm.patch`：

- `build_cache_warmup_request_for_wire(request, true)` = `request.clone()`，
  只把 `max_tokens` 改成 1、`stream` 清空；
- `Session.cache_warm_ok` + `cache_warm_due()`：首轮、key/路由变化、
  TTL 90%、失败退避四种触发；
- warm 本地 key = `prompt_cache_key + provider + base_url`；
- Chat 之外的 wire 保持旧行为，避免 Anthropic thinking budget 被改。

审计脚本 `scripts/prefix-audit.py` 同步改成按 `max_tokens == 1` 识别
warm，并断言 warm 的 `messages` 与真实首轮**完全相等**，而不是前缀关系。

## 5. 仍未解决

1. **工具结果投影**：引擎当前 `route_inline_char_budget` 是上下文窗口的
   3%（128k → 15k 字符），远大于稳态 99% 所需的每轮新增。需要在引擎侧
   接 Deva 三段式，而不是继续调 key。
2. **多 provider 并发**：同一 session 切模型仍会让 prefix 与 key 同时变。
   设计上要求每会话冻结 model/effort；UI 切换应新开会话。
3. **压缩后的 TTL**：压缩产生新前缀，第一次请求必然冷；是否立即 warm
   需要长会话实测。

## 6. V3.1：每轮只发变化量，不回放文本轮 reasoning

上一版把「首轮」做到了 99.02%，但稳态仍然只有 98.1–98.9%。2026-11-23
用抓包把每一轮新增字节拆开，找到两个持续漏点。

### 6.1 `<turn_meta>` 每轮重复会话常量

抓包（4 条 messages，8.1k prompt）显示，每个用户消息后面都挂着约 340 字符
的 `<turn_meta>`：

```text
Current local date: 2026-11-23
Current workspace: /...
Current permission posture: Full Access
Current sandbox posture: full access (sandbox disabled)
Estimated conversation input: 2090 / 256000 context tokens (0.8%)...
```

其中只有最后一行每轮真的变；其余四行是会话常量，第一次写进历史后已经
被缓存，再写一遍只是多付一次 miss。Deva 的 1110 条消息会话里
`Current local date` / `Current workspace` / `permission posture` 出现 **0 次**；
Reasonix 的 `host_context.go` 也把 host facts 当作「per request projection,
stored nowhere」，而不是 transcript。

改法：引擎记录上一次写进历史的稳定值，只有变化时才追加。普通一轮的
用户消息从 370 字符降到 14 字符（只剩用户原文），body 每轮只长 84–88
字节。上下文估算只在 `>= 85%` 警告阈值或 planned compaction 时出现，
与 `context_pressure_message` 已有的「阈值标签，不暴露连续百分比」契约一致。

### 6.2 文本轮回放上一轮的 `reasoning_content`

DeepSeek 文档的约定是：上一轮的 CoT 不拼接进下一轮 context；只有带
`tool_calls` 的 assistant 消息在后续工具轮里需要 `reasoning_content`
（否则直连 API 400）。Codewhale 原实现把每个 assistant 消息的 thinking
都写回 wire，导致：

- 普通文本轮每轮回放上一轮思考；
- 真实编码轮一轮思考几千 token，下一轮全部变成新的 miss；
- 这些思考还会被模型当成当前上下文，重复触发（代码里已有
  “feeds the model its own past reasoning and re-triggers it” 的注释）。

改法：`build_chat_messages_with_reasoning` 只对「带 tool_calls /
server_tool_calls」或「没有可见文本的 reasoning-only」消息回放
`reasoning_content`；普通文本轮确定性省略。规则仍然只依赖消息本身，
不依赖后续历史，所以同一消息在第 N / N+1 轮字节一致。

验证：Magpie/opencode-go 对「文本轮不带 reasoning」和「工具轮不带
reasoning」都返回 200；直连 DeepSeek 仍按原契约保留工具轮回放。

### 6.3 实测

干净 home、`auto/deepseek-v4.1-flash`、10 轮、每轮只说一句话。第一行是
维护用的原样 warm（`out=1`），不进入回合命中率；真实回合从第二行开始：

| 请求 | prompt total | cached | 命中 |
|---:|---:|---:|---:|
| warm（不计） | 9,175 | 0 | — |
| 真实 1 | 9,175 | 9,088 | 99.05% |
| 真实 2 | 9,193 | 9,088 | 98.86% |
| 真实 3 | 9,211 | 9,088 | 98.66% |
| 真实 4 | 9,229 | 9,088 | 98.47% |
| 真实 5 | 9,247 | 9,216 | 99.66% |
| 真实 6 | 9,265 | 9,216 | 99.47% |
| 真实 7 | 9,283 | 9,216 | 99.28% |
| 真实 8 | 9,301 | 9,216 | 99.09% |
| 真实 9 | 9,319 | 9,216 | 98.92% |
| 真实 10 | 9,337 | 9,216 | 98.70% |

- 真实回合合计 **91,648 / 92,560 = 99.02%**；
- 每轮真实新增只有约 18 token，其余是 DeepSeek 64-token 块的边界抖动；
- 原样 warm 让真实首轮直接达到 99.05%，不是 0%。

同一次 10 轮在 `/tmp/cw-real6`（Magpie 把该客户端识别为 `hiq` 通道）只有
**98.12%**。抓包对比发现 Magpie 的 `hiq` 路径会在转发上游时把每轮请求
多写约 370 字节（`up_bytes` 每轮 +457，而我们发出的 body 只 +88），
这是网关侧改写，不是 harness 字节。**不依赖 Magpie 的中性路由已经达到
99.02%**；这也印证了用户的要求：核心优化必须在 harness，而不是网关。
