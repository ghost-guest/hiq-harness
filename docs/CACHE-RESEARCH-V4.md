# Prompt Cache 调研 V4：把「本地前缀」和「上游命中」分开算

> 本轮目标来自用户：不绑定 Magpie / cc-switch，不靠换上游，
> 只从 harness 出发，把稳态命中率做到 99% 以上。
>
> 结论先说：**99% 不是靠某一个开关，而是四个量同时受控**——
> 稳定前缀足够大、每轮新增足够小、会话身份足够稳、每次 miss 可归因。
> 本轮把第四个量（归因）和第三个量（身份）补上了，并给出了前两个量的
> 可执行预算。

调研范围：`/tmp/hiq-cache-research-20261122/evidence` 下 44 个项目的
cache 相关源码/文档（Reasonix、pi、K-brain、Deva、Octet、Codewhale、
OpenCode、Tianshu、Galley、CC-switch、Rebon、Caveman、Mistermorph、
TokenEconomizer 等），加上本机 57 条真实请求与 2 组受控探针。

---

## 0. 一句话结论

`hit ≈ 1 − Σ新增 / Σ前缀`。前缀是分母，新增是分子。

- 只优化首轮预热，最多把「第一次的整段 miss」变成「第一次的 G+T hit」；
- 不压每轮新增，工具结果一多，后面每一轮都会把平均值拉回去；
- 不固定会话身份，同一段字节会被上游分到不同缓存命名空间，命中率随机跳变；
- 不做归因，看到 37% 时无法判断是「我们改了前缀」还是「上游没返回缓存」。

本项目当前的状态是：**本地前缀已经稳定，但真实会话里上游只返回 G+T 的
8192 token 命中，G+T 之后整段历史没有复用**。这不是 prompt 写法问题，
而是请求被分到了不同缓存副本（或 relay 只缓存了静态段）。所以本轮
同时做「身份补齐」和「归因补齐」，并把工具结果预算列为下一根杠杆。

---

## 1. 真实数据：本地稳定 ≠ 上游命中

### 1.1 57 条真实请求（`~/.hiq/orbit-events.ndjson`）

同一桌面进程、同一 workspace、17 个工具、tool schema SHA 全程
`8dd7b727…` 不变，`prefix_check` 57/57 都是 `stable`：

| 观测 | 数值 |
|---|---|
| system / tools 本地哈希 | 57 条全部不变 |
| tool schema | 31,093 B，SHA 全程一致 |
| 命中 8192 的请求 | 大量（正好是 G+T 的 token 数） |
| 命中 50,560 / 50,640 | 只有连续热请求 |
| 命中 0 的请求 | 冷启动或换副本 |

典型序列（同一会话，间隔 5–20 秒）：

```text
hit 8192  / in  14372   ← 只有 G+T
hit 14592 / in  17069
hit 8192  / in  20562   ← 掉回只剩 G+T
hit 8192  / in  22151
hit 17408 / in  30156
hit 30720 / in  33172
hit 33536 / in  36083
hit 50560 / in  50640   ← 整段命中
```

本地前缀没有动，命中却在「G+T」和「全量」之间跳。唯一解释是请求落到了
没有这份历史的缓存副本上，或者 relay 只保留了静态段。

### 1.2 干净探针（`/tmp/cw-real6y`，10 轮真实回合）

`91,648 / 92,560 = 99.02%`；每轮真实新增约 18 token，其余是 DeepSeek
64-token 块边界抖动。说明**只要前缀稳定且每轮新增足够小，99% 是可达的**。

### 1.3 K-brain 的诚实参照

`Stack-Cairn/K-brain/docs/testing/2026-10-07-prompt-cache-stability.md`：
9,022 cold → 8,704 cached；稳态从 95.95% 逐轮降到 92.54%；16 请求合计
82.89%，单次最高 98%。作者明确说 97% 不能保证。

它和本项目的差别不在 prompt 写法，而在**每轮新增**：K-brain 每轮
170–400 token，9k 前缀下算术上限就是 92–96%。

---

## 2. 算术：99% 需要什么样的预算

设稳定前缀 `B`，每轮新增 `n`，共 `N` 轮：

```text
平均命中 ≈ 1 − n / (B + n·(N+1)/2)
```

| B | n | N | 平均命中 |
|---:|---:|---:|---:|
| 9k | 100 | 10 | 98.9% |
| 9k | 170 | 10 | 98.1% |
| 9k | 400 | 10 | 95.6% |
| 9k | 1,000 | 10 | 89.5% |
| 30k | 300 | 30 | 99.0% |
| 30k | 1,000 | 30 | 97.8% |

两个直接推论：

1. **短会话不可能靠「优化」达到 99%**：首轮任务正文本身就是新增。
   9k 前缀 + 1k 首条任务，首轮上限 90%；3 轮会话平均上限 96.7%。
2. **长会话可以**：前缀越大、轮数越多，同样的新增越便宜。
   所以策略必须是「让会话活得更久、前缀更大、每轮更瘦」，
   而不是「每轮都压缩一次」。

---

## 3. 位置成本：尾部追加免费，头部插入最贵

Reasonix `benchmarks/tool-surface-cache/README.md`（deepseek-chat，
1278-token system + 10 tools）：

| 变更 | hit tokens | 相对 1920 基线 |
|---|---:|---:|
| 尾部追加 | 2048 | 更多 |
| 头部插入 | 1024 | −896 |
| 就地编辑第 5 个工具 | 1536 | −384 |

原句：**"The cost is the position, not the change."**

由此得到本项目 L1 的硬规则（已落地）：

```text
G global system   宪法 + core execution        跨项目字节一致
T tools           工具目录，稳定排序            不随会话变化
S session prefix  environment/memory/goal       system 之后、tools 之后
H history         只追加                        不改写
D dynamic tail    turn_meta/context_update     只动尾部
```

`S` 必须放在 `T` 之后：这样 `S` 漂移时 G+T 仍然命中；如果把 `S` 放回
system 末尾，`S` 每变一次，后面 26KB 工具目录全部作废（这是 11-22 的
结构性 16% 首轮命中）。

---

## 4. 机制矩阵（本轮新增证据）

| 项目 | 机制 | 本项目落点 |
|---|---|---|
| Reasonix `cache_shape.go` | system/tools/body-chain 三段 hash + 归因 | 本轮 `CacheAuditSnapshot` |
| Reasonix `cachehit_e2e_test.go` | mock 按字节前缀算命中，尾部中位数 ≥85% | 下一步回归门禁 |
| DeepSeek Harness `session-prefix.md` | request-only、实例内冻结、变化走 append-only | 已有 `refresh_pinned_header_for_turn` |
| K-brain `cache_policy.go` | 只压工具结果，不压稳定块 | 下一步工具预算 |
| Deva 实测 603 个 tool-results | 按年龄降级 Full→Summary→DiskRef | `crates/context` 已有，待接桌面 |
| Octet `cache_warmer.rs` | clone 请求只改 `max_output_tokens=1` | 已落地 |
| Octet `CACHE_AUDIT.md` | 断点回看 20 block，保留前一个 user boundary | Anthropic 场景 |
| pi `cache-warming.ts` | TTL 90%，预算 thinking 不可重放 | 已落地 |
| Tianshu `cache-diagnostic.ts` | `cacheRead` 单调，下降=前缀截断 | 本轮归因日志 |
| Tianshu changelog | 重复 "继续" 不能共享 frozen key | 回归用例待补 |
| Galley issue 08 | 订阅后端 `session_id` 头 0/6→6/6 | 本轮对所有 OpenAI 兼容路由发送 |
| Codex `prompt_cache_key.rs` | 稳定前缀派生 key + session-id | 已有 |
| Caveman `cache_key.go` | key 只由稳定前缀派生，新会话可读旧 G+T | 已有 |
| CC-switch `cache_injector.rs` | 4 断点预算 | Anthropic 场景 |
| Claude Code `cachedMicrocompact.ts` | `cache_edits` 删除旧工具结果，不动前缀 | Anthropic 专属 |
| Rebon `idle_compaction.rs` | 空闲过 TTL 才压缩，冷恢复也 arm | 下一步压缩策略 |
| Mistermorph `cache.go` | 历史在 meta 之前，逐条渲染 | 已满足 |
| opencode `tool-history.ts` | system 更新等所有 pending tool call 结束 | 已满足 |

---

## 5. 本轮落地的改动

### 5.1 每次请求做四层归因

`PromptInspection` 新增：

- `session_prefix_hash`：tools 之后那条 session context 的字节；
- `history_message_hashes`：其后每条 wire message 的逐条 hash。

引擎在 `attach_cache_identity` 里对比上一轮：

| 变化 | 日志含义 |
|---|---|
| static / tools | 整包冷，必须重新 warm |
| session prefix | tools 之后全 miss，但 G+T 仍可能命中 |
| history 第 N 条 | 已发送的消息被改写/截断，前缀复用失败 |
| 全相等 | 本地没变；命中下降只能来自上游/命名空间 |

来源：Reasonix `cache_shape.go` 的分段 hash，Tianshu
`cache-diagnostic.ts` 的「cacheRead 下降=前缀截断」。

### 5.2 会话身份补齐

所有 OpenAI 兼容路由（含 `Custom` relay）现在同时发送：

- body `prompt_cache_key`（稳定前缀派生，新会话可读旧 G+T）；
- header `session_id` / `session-id`（Galley 实测唯一决定变量）；
- header `x-session-affinity`（OpenCode 的 per-thread 粘性，引擎按 Runtime
  thread id 注入）。

三者值相同或同源；未知 header 会被 HTTP 服务忽略，不会改变语义。

### 5.3 `CODEWHALE_BASE_URL` 对 Custom provider 生效

此前 `Custom` 的 base_url 只来自 `[providers.<name>]`，导致
`scripts/run-hiq.sh` 设的代理地址被忽略：engine 进程里明明有
`CODEWHALE_BASE_URL=http://127.0.0.1:57113`，hiq-proxy 的
`requests` 却一直是 0，出站 UA 仍是 `Mozilla`。

现在 Custom 也会读这个显式覆盖，于是：

```text
engine → hiq-proxy (UA hiq/0.1.0) → 任意上游
```

代理不是 Magpie 专属，换 cc-switch 或任何 OpenAI 兼容网关都一样。

---

## 6. 下一根杠杆：工具结果预算

当前 `route_inline_char_budget` = 窗口 3%（128k → 15k 字符 ≈ 3.75k token）。
对 9k 前缀，一条大结果就能把该轮打到 60% 以下。

已有但未接桌面路径的资产：

- `crates/context::ToolResultTier`（Full→Summary→DiskRef，文案对齐 Deva）；
- `plan_degradation`（按年龄降级）；
- 引擎原生 `purge offload` + `retrieve_tool_result`；
- `fit_to_inline_budget` 的 head+tail+recovery footer。

已落地（V5，2026-11-23）：

1. **单轮聚合预算**：同一个 model step 里所有工具结果共享一个
   「新增字符预算」，按调用顺序用 `remaining / results_left` 分配，
   超出后降为 DiskRef 收据。实现：`core/engine/context.rs`
   `ToolResultBatchBudget` + `turn_loop.rs::process_tool_results`；
2. **预算来源**：`min(窗口 3%, 上次请求 input token 的 1%)`。
   下限从草案的 2k 下调为 **320 字符**：12k 前缀下 2k 字符≈500 token=4%，
   命中上限 96%，与 99% 目标矛盾；320 只保证 Deva 实测的 ~110 字符
   DiskRef 收据装得下。一批 n 条结果时预算再抬到 `128×n`，
   保证「每条 tool_use 都有 tool_result」的硬约束；
3. **先落盘再投影**：Reasonix `MaxToolOutputBytes` 的顺序——完整 artifact
   先写成功，footer 才承诺 `retrieve_tool_result ref`；
4. **取回工具常驻**：`retrieve_tool_result` 不再 deferred。否则模型收到
   收据后要先 `tool_search`，两次改写 tools 段，比不降级还伤缓存；
5. **年龄降级只在缓存将过期时做**（Rebon `idle_compaction`），
   不在热前缀上重写历史——仍未接桌面路径，列为后续；
6. **回归门禁**：`scripts/probe-tool-budget.sh` 用 32,514 字符的
   `head -1` 输出验证 `tool.context` 的 `context_chars`，
   断言「模型视图 ≤ 预算」「artifact 存在」「不出现 tool_search」。

已落地（V5.1，2026-11-23）：

7. **取回直通**：`retrieve_tool_result` 跳过批量预算的第二次截断。
   它是唯一的「展开」原语；再截它等于把 8.3k 的 summary 变成 91 字符收据
   并生成新 artifact，模型只能无限追 ref（探针实测 7 步、3 个 artifact）。
   工具自身的 `max_bytes`（默认 8 KiB）已是权威，逐结果投影仍保留 3% inline 上限。
   同一规则早已用于 `read_budget_bytes` / `evidence_available`。
8. **工具面按首次激活顺序追加**：`ToolActivationCache` 新增 append-only
   `order`，LRU 的 `record_use` 不碰它；出站 `tools` 的 deferred 尾段按它排序。
   Reasonix 实测「尾部追加免费、中间插入作废后缀」；Octet 要求确定性排序。
   `scripts/probe-tool-surface.sh` 用 mock 上游脚本化 `Web`→`Git` 两次激活，
   逐字节断言前一次 `tools` 是后一次的字节前缀。

实测与剩余杠杆见 `docs/HANDOFF.md` 的 V5 / V5.1 段。

---

## 7. 验收命令

```bash
cd /Users/mac_522/Desktop/personal-Agentharness
python3 scripts/prefix-audit.py --engine /tmp/kh/codewhale/target/debug/codewhale --turns 3

cd /tmp/kh/codewhale
cargo test -p codewhale-engine --lib client::tests::session_id_header_covers
cargo test -p codewhale-engine --lib client::tests::prompt_inspection_separates

curl -s http://127.0.0.1:57113/__hiq/health   # requests 应随真实回合增长
```

---

## 8. 诚实边界

- 上游把同一段字节分到不同副本时，harness 只能让「同一会话尽量粘」，
  不能保证副本一定有缓存；这类 miss 现在会被归因成「本地全相等」。
- 短会话（<5 轮）的首轮任务正文无法变成 hit；99% 是长会话稳态指标。
- 压缩必然产生一次整段冷写；只能用「晚压、少压、压后立即 warm」摊薄。

---

## 9. V6：工具面冻结 + 只保留字段在场（2026-11-23 晚）

### 9.1 归因：低命中会话不是「尾巴大」，是整段被改写

按 session 聚合 `~/.config/magpie/usage.jsonl`，65%–76% 的会话有一个共同形状：

```text
09:11:32 in=  871 cached= 9216  tools=31559
09:11:38 in=14229 cached=    0  tools=44186   ← 一次 tool_search 激活
09:11:44 in=  472 cached=13312  tools=44189
```

工具块在 messages 之前；激活插入 12.6 KB schema，插入点之后（整段历史）全 miss。

### 9.2 两条机制

| 关注点 | 文件 | 做法 | 依据 |
|---|---|---|---|
| 工具面 | `core/engine/tool_catalog.rs` | `HIQ_TOOL_SURFACE=frozen`：首请求广告整份目录，`defer_loading` 全清；整场字节不变 | Dim `tool_binding.rs:5-8` |
| 思维链回放 | `client/chat.rs` | Custom+DeepSeek 路由：工具轮只发 `reasoning_content: ""`，文本轮删字段；一手 DeepSeek 保持 placeholder | 本机真实上游 4×3 对照；Dim `request.rs:924` |

实测（`probe-cache-real.sh`）：工具块 96,883 B 整场不变，`replayed_reasoning_chars=0`；
7 请求里第 2–7 个请求 97.6%–99.78%，去首请求 98.3%。修前同规模会话中间会掉到 0%。

### 9.3 为什么还不到 99.5%

`命中 = 1 − 新增/总量`。新增已经只剩模型自己的 tool_use + 工具结果：

| 前缀 | 每轮新增 | 稳态命中 |
|---|---|---|
| 29k | 500 | 98.3% |
| 100k | 500 | 99.5% |
| 200k | 500 | 99.75% |

自动压缩阈值是窗口的 ~85%（256k → ~217k），真实长会话会自然进入 100k+ 区间。
短会话（首请求冷启动 27k）在算术上不可能平均 99%。

### 9.4 开关

- `HIQ_TOOL_SURFACE=frozen|deferred`（启动器默认 frozen）
- `HIQ_REASONING_REPLAY=full`（回到完整 CoT 回放）
- `HIQ_TOOL_BUDGET=off|<chars>`（V5 的工具结果聚合预算，未变）
