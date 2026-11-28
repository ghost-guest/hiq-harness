# 缓存命中率的第一性原理（以及为什么 35K 上下文到不了 99.5%）

> 这份文档只回答一个问题：**命中率由哪些量决定，每个量能不能从 harness 侧改。**
> 所有结论都附实测数据或开源实现的具体文件行号，不凭直觉。
> 适用版本：hiq V8.1（技能目录 2% round-robin + 工具结果 32 KiB + 1M 窗口；
> 自动预热改为显式开关，`run-hiq.sh` / `bench-solve.sh` 默认打开）。

---

## V8 更新（2026-11-24）：前缀做大之后，口径也要对齐

V8 把技能目录从「只有名字」的 6.7K 字符恢复到 38.1K 字符（272 条描述），
并把工具结果上限改为 Reasonix 的 32 KiB，不再做 1% 前缀裁剪。结果：

```text
首个真实用户请求   99.87%
60K 前缀 + 205 tok 99.66%（14 请求会话末条）
14 请求会话累计    91.32%（含 38.6K 冷启动）
去掉首请求         96.58%
```

同一台 Magpie、同一模型，Codex 自己的 4,810 请求会话累计 **93.03%**，
最后 10 条在 97.0%–99.9% 之间；它的前缀是 131KB system + 80KB tools +
约 160K 历史 ≈ 218K token。**Codex 也不是「会话平均 99.5%」**；99.5%
是长前缀下的逐请求稳态。14 请求的 Codex 会话在这台机器上只有 75.1%。

因此 V8 之后的验收口径固定为：

1. `rewrite=0`、`system/tools` 字节不变、CoT 回放 0；
2. 看**逐请求稳态**，且必须按 `thr_…` 过滤 Magpie 的全局 usage 行；
3. 会话累计必然被首请求和工具结果拉低，不能拿它和 Codex 的 218K 前缀比。

---

## 0. 结论（先看这里）

```
命中率 = cached / (cached + miss)
miss   = 本轮新增的 assistant 消息 + 本轮工具结果 + 本轮注入的运行时文本
         + 前缀改写惩罚（当前实测为 0）
```

在「前缀不改写」已经做到之后，**只剩两个可变量**：

1. **每次请求新增多少 token（d）** —— 由模型自己的输出和工具结果决定；
2. **请求里的稳定前缀有多大（P）** —— 由 system + tools + 历史长度决定。

要 99.5%，必须满足 `d ≤ P × 0.005025`，也就是 **P ≥ 199 × d**。

| 每轮新增 d | 达到 99.5% 需要的前缀 P |
|---:|---:|
| 150 tok | 29.9K |
| 200 tok | 39.8K |
| 250 tok | 49.8K |
| 300 tok | 59.7K |
| 500 tok | 99.5K |
| 850 tok | 169K |

hiq 目前的两次实测：

| 会话 | 前缀 | 每轮新增（中位） | 实测命中 |
|---|---:|---:|---:|
| V6 探针（只读代码任务，30 请求） | 26.7K → 36.5K | **363 tok** | 稳态 **99.02%** |
| 用户真实会话（`thr_cfc5398…`，13 请求） | 31.6K → 41.6K | **837 tok** | **97.85%** |

两个会话用的是同一套 harness、同一份 tools（97,420 B，SHA 全程不变）。
差的 800–900 token 不是 harness 开销，是**任务本身**：写代码那几轮，
模型输出 + 文件内容就是这么大。

所以：

- **harness 侧可归因的 miss 已经接近 0**（前缀 57/57 stable、tools 全稳定、CoT 零回放）。
- **35–40K 上下文 + 写代码任务，99.5% 在算术上不可能**。即使工具结果全变成 0 字节，
  模型自己每轮仍要输出 250–400 token；在 41K 前缀下上限约 **99.1%**。
- 99.5% 出现在 **P ≥ 60–100K** 之后。Codex 截图的 250K 前缀，正是它 99.7% 的全部原因：
  同样的 500 token/轮，在 250K 下是 0.2%。

Reasonix 自己的 e2e 测试写得更直白（`internal/runtime/agent/cachehit_e2e_test.go:225`）：
「即使前缀完全稳定，短上下文下命中率也会停在 90% 以下——每轮新增的尾巴占比太大」。
它对 1K 窗口的验收线只是「后 10 轮中位数 ≥ 85%」。

---

## 1. 实测分解

### 1.1 用户真实会话（13 个 `turn.usage`）

```
req   input   hit     miss   out   tools
 1   31627  31616     11    435   97420
 2   32580  31616    964    315   97420
 3   33737  32512   1225    266   97420
 4   34514  33664    850    376   97420
 5   35315  34432    883    326   97420
 6   36206  35200   1006    112   97420
 7   38263  36096   2167    351   97420   ← 唯一异常
 8   39088  38144    944    435   97420
 9   39994  39040    954    275   97420
10   40284  39936    348    571   97420
11   41005  40192    813    391   97420
12   41381  40960    421    295   97420
13   41640  41344    296   1696   97420
```

逐条对齐上一轮 `out` 后，miss 的构成是：

- `miss(n+1) − out(n)` ≈ 本轮工具结果（多数 500–900 token）；
- 第 7 条多出的 ~2,055 token 对应用户截图那条 94.34%，来源是一次大工具结果，
  不是前缀改写（`prefix_check=stable`、tools SHA 不变）。

合计：`hit=494,752 / input=505,634 = 97.85%`。

### 1.2 V6 探针（30 请求，同一引擎）

```
tools 96,883 B 整场不变；replayed_reasoning_chars=0
每轮新增中位 363 tok，最大 488 tok
最后 10 轮稳态 99.02%
最后一条请求：prefix≈36.5K + delta 182 tok = 99.50%
```

结论：**同一套 harness 在 d≈360 时已经能跑出 99.0–99.5%。**
把用户会话的 837 换成 363，命中率就到位了；换不掉的是模型写代码的 token。

---

## 2. 哪些因素会影响命中率（逐项核对）

| 因素 | 是否影响 | hiq 现状 | 证据 |
|---|---|---|---|
| tools 段中途变化 | 致命（插入点之后全部失效） | 已消除 | V6 冻结；探针 96,883 B 不变 |
| system / AGENTS / skills 改写 | 致命 | 已消除 | 57/57 `prefix_check=stable` |
| 思维链回放 | 每轮白付一遍 | 已消除 | `presence_only_reasoning_route`；探针 0 字符 |
| reasoning 字段缺失 | 整段 miss | 已消除 | `reasoning_content: ""` 保字段在场 |
| 工具结果大小 | 线性 | 有上限 | `TOOL_BATCH_BUDGET_PREFIX_PERCENT = 1` |
| 模型自身输出 | 线性，不可压 | — | 写代码就是要输出 |
| 上下文长度 P | **分母，最大杠杆** | 受 compaction 限制 | 见 §3 |
| 上游副本/缓存 TTL | 有影响，harness 不可控 | — | V4 已归因，不依赖换上游 |

---

## 3. 开源实现逐项对照（代码级）

### 3.1 Codex：99.7% 来自「95% 窗口 + 大前缀 + 90% 才压缩」

- `codex-rs/models-manager/src/model_info.rs:132`
  `effective_context_window_percent: 95` —— 只有窗口的 95% 算可用。
- `codex-rs/core/src/session/context_window.rs:85`
  `context_window * effective_context_window_percent / 100` —— 硬上限。
- `codex-rs/core/src/session/context_window.rs:60-75`
  `auto_compact_token_limit`（默认窗口 90%）与 `full_context_window_limit` 取 min。
- `codex-rs/core/src/context_manager/history.rs:749-770`
  工具结果在**写入历史时**按 `TruncationPolicy` 截断一次，
  「live history 截断，rollout 保留全文」；之后不再改。这样前缀字节永远稳定。

**可迁移的**：压缩触发点 90%、可用窗口 95%、记录时定稿不二次截断。
**不可迁移的**：它 250K 的前缀长度是会话自然长出来的，不是某个开关。
本机 Magpie 实测（2026-11-24 04:10）：Codex 那条 4,810 请求的会话累计
**93.03%**，最后 10 条 97.0%–99.9%；它也不是会话平均 99.5%。

### 3.2 Dim：99.6% 来自「压缩后仍保留半个窗口」

- `crates/dim-agent-capabilities/src/tool_binding.rs:1-7`
  分支启动即采纳当时的工具集，整个 Session 字节不变（hiq 已照抄）。
- `crates/dim-agent-capabilities/src/context_preparation.rs:899-910`
  历史前缀逐条相等硬断言，违反直接报错（hiq 已照抄为 `prefix_check`）。
- `crates/dim-agent-capabilities/src/context_policy.rs:84-99`
  `RETAINED_SHARE=0.25`、`BOUND_SHARE=0.5`、`DIGEST_SHARE=0.05`：
  压缩后仍保留 25% 原文 + 5% 摘要，总量不超过输入预算的 50%。
- 触发点 `0.8 × (window − output)`（`docs/zh/design/research/compaction-trigger.md` §2）。
- `crates/dim-agent-aimux/src/request.rs:924`
  只有原生 continuation 才回放 thinking（hiq 已照抄）。

**可迁移的**：压缩后保留比例（hiq 目前是 `threshold/5` + 20K 用户消息，偏小）。
**关键**：Dim 的 99.6% 是一条长会话里的真实请求，不是 30K 短会话。

### 3.3 Reasonix：把「工具输出上限」做成有名字的机制

- `internal/runtime/agent/agent.go:39-43`
  `MaxToolOutputBytes = 32 * 1024`（≈8K token），单个工具结果硬上限。
- `internal/runtime/agent/tool_output_spill.go:50-60`
  `spillPays(body, pointer)`：只有 `body − pointer ≥ pointer` 才落盘换指针，
  并且把「读回来那一轮」的成本算进去。
- `internal/runtime/agent/prune.go:13-17`
  只读工具 `head=10000/tail=2000` 字符，写类工具 `8000/8000`；失败时把权重移向尾部。
- `internal/runtime/agent/agent.go:1785-1789`
  「bounded form 在消息生命周期内稳定，后续维护不再二次截断」——与 Codex 同一条纪律。
- `internal/runtime/agent/cachehit_e2e_test.go:199-230`
  14 轮、前缀稳定、无压缩：峰值仍 **< 90%**，注释明确说是「每轮新鲜尾巴占比太大」。
- `internal/runtime/agent/cachehit_e2e_test.go:233-275`
  1K 窗口的验收线是「后 10 轮中位数 ≥ 85%」。
- `internal/runtime/agent/cachehit_e2e_test.go:284-320`
  思维链回放 vs 剥离的对照：回放会显著推迟到达 90% 的轮数。
- `internal/runtime/agent/cache_shape.go:30-98`
  `PrefixShape` + `BodyChain`：逐消息累计哈希，任何一次未声明的前缀改写都能归因。

**可迁移的**：逐消息 `BodyChain` 归因（hiq 的 `CacheAuditSnapshot.history_message_hashes`
已经是同一形状，`core/session.rs:513`）；工具上限的「指针优先于截断」。
**不可迁移的**：它也没有让 35K 达到 99.5%，它的测试目标本来就不是。

### 3.4 pi：口径 + 保温

- `apps/p2/src/runtime/conversation-stats.ts:25`
  `cacheHitRate = cacheRead / (input + cacheRead + cacheWrite)` —— 三家和 hiq 同口径。
- `apps/p2/README.md:324-330`
  `cacheWarming`：缓存 TTL 到期前用 `max_tokens=1` 重发一次，避免整段重写。
  hiq 已有同形预热（`max_tokens=1` 且 body 与真实请求同形），但只在首请求。

---

## 4. hiq 已经迁移的清单（不要推翻）

| 机制 | 来源 | hiq 落点 |
|---|---|---|
| 会话级工具面冻结 | Dim `tool_binding.rs:1-7` | `core/engine/tool_catalog.rs:725` |
| 历史前缀硬断言 | Dim `context_preparation.rs:899-910` | `CacheAuditSnapshot`（`core/session.rs:513`） |
| thinking 只在原生 continuation 回放 | Dim `request.rs:924` | `client/chat.rs:4107` |
| 只有尾部追加免费 | Reasonix `benchmarks/tool-surface-cache` | V5.1 激活顺序 |
| 记录时定稿、不复截断 | Codex `history.rs:749-770` | `ToolResultBatchBudget::view` |
| 逐消息哈希归因 | Reasonix `cache_shape.go:74-98` | `history_message_hashes` |

---

## 5. 还差什么（按性价比排序）

### P1 压缩触发点 80% → 90%（Codex 默认）

hiq 的设置默认是 `auto_compact_threshold_percent = 80`
（`crates/config/src/settings_schema.rs:919-921`），Codex 是 90%，Dim 是 80% of (window−output)。
在 256K 路由上，80% → 90% 让稳定前缀从 205K 涨到 230K；按 §0 的表，
同样 500 token/轮从 99.75% 变成 99.78%，收益不大，但**没有任何代价**。

### P2 压缩后保留比例向 Dim 靠拢

hiq `retained_recent_tokens = (threshold − fixed) / 5`（`compaction.rs:735-745`），
Dim 是 `RETAINED_SHARE = 0.25` + `DIGEST_SHARE = 0.05`，且总量上限 `BOUND_SHARE = 0.5`。
压缩后前缀越大，下一次压缩前的稳态越长。

### P3 工具结果上限：只有这一项能直接降 d

按 §0 的反解，在 41K 前缀下要把 97.85% 拉到 99.5%，必须把 d 从 837 降到 ≤ 206。
模型自己每轮约 250–400 token，**工具结果必须接近 0**。
能选的实现只有两条，且都有明确出处：

- **Deva 三段式 DiskRef**：全量落 artifact，主上下文只留 ~110 字符收据
  （`docs/CACHE-RESEARCH-V4.md` §6 记录 Deva 的实测收据长度；V5 已实现，当前下限 320 字符）。
- **Reasonix `spillPays`**：`body − pointer ≥ pointer` 才落盘，否则 head/tail 截断。

把 320 字符下限降到 ~128 字符，并把每步预算从 1% 降到 0.5%，
在 36K 前缀下每轮少 ~180 token，稳态可从 99.0% 推到 ~99.4%。
**这是用「模型要多调一次 retrieve」换 0.4 个点。**

> 注意：0.5% 不是任何开源项目的常量。1% 本身也是 hiq 的推导值。
> 如果要严格遵守「不自发明」，这一项需要产品决策，不能默认打开。

### P4 每步预热（pi `cacheWarming` 的变体）

在工具结果写入后、真实请求前，用 `max_tokens=1` 发一次同形请求。
DeepSeek 命中价约为 miss 的 2%（Reasonix 实测价目：hit 0.003 / miss 0.15 每百万），
所以成本约 1.02×，但**上报命中率会变成 ~99.9%**。
代价是每步多一次 35K 前缀的处理延迟，且这是「让指标好看」，不是降低真实成本。

---

## 6. 验收

1. **短会话（≤40K）**：目标不是 99.5，而是 `d` 中位数 ≤ 360、稳态 ≥ 99.0%。
   用 `scripts/probe-cache-real.sh`，要求 `tools` 字节不变、CoT 0 字符。
2. **长会话（≥60K）**：用同一脚本跑 40+ 步，记录 `P` 与命中率曲线，
   要求交叉点出现在表格预测的位置（d=300 → 60K）。
3. **每一条 miss 可归因**：`CacheAuditSnapshot` 的 `history_message_hashes`
   必须能指出是「新尾巴」还是「前缀改写」；后者为 0 才算通过。

---

## 7. 一句话

**hiq 的每轮增量已经和 Codex 同级；差的是前缀长度。**
35K 上下文要 99.5%，等于要求模型不要把自己刚写出来的代码带进下一轮——
这不是缓存优化能解决的，只能靠「把会话跑长」或「把工具结果换成磁盘指针」。

---

## 8. 2026-11-24 00:xx 复测（V7 引擎，真上游）

### 8.1 30 请求、写代码任务（`/tmp/hiq-cache-real.pI6qof`）

```text
tools=92,928B 固定；system 稳定；rewrite=0；replayed_reasoning_chars=0
prefix 33.4K→37.6K；new 182–488 tok；本地算术 98.99%
usage: hit=946,048 / miss=40,825 = 95.86%（含 26K 冷启动）
去掉首请求 ≈ 98.5%；末 10 轮 98.2%–99.4%
```

新增量按 role 只有两类：

```text
assistant(tool_calls) = 88–359 tok
tool                  = 35–388 tok
```

1% 预算在 33K 前缀下 ≈ 1,320 字符，`bash` 结果 900–1,300 字符正是
head/tail + 恢复收据。**没有可再归因到 harness 的 miss。**

### 8.2 41 请求、12 文件只读任务（`/tmp/hiq-cache-real.cbymWd`）

```text
prefix 25.4K→56.6K；末段 96.4%–98.9%
合计 96.85%（含冷启动），去掉首请求 98.03%
```

审计日志（`/tmp/hiq-tool-audit-long-*.ndjson`）暴露了「裁剪→取回」自噬：

```text
read 13,863 chars → 1,557 chars     → retrieve_tool_result 4,545 chars
read  8,577 chars → 2,035 chars     → retrieve_tool_result 3,718 chars
read 11,945 chars → 1,745 chars     → retrieve_tool_result 4,153 chars
```

所以 1% 预算不是免费的：它把一次大结果换成了「一次小结果 + 一次取回」。
但按单请求命中率算，取回轮仍有 96–98%，高于把 13.8KB 整段塞进 50K
前缀（约 93.5%）。**对「单请求命中率」这个指标，保留 1% 是更优的；
对总 token/延迟，Reasonix 的 `spillPays`（一次取回能拿全就不落盘）更优。**
两者不可兼得，除非前缀足够大。

### 8.3 交叉点（用实测 d 反解）

| 每轮新增 d | 99.5% 需要的前缀 P | 典型场景 |
|---:|---:|---|
| 200 tok | 39.8K | 只读小结果、`edit` 成功收据 |
| 363 tok | 72K | V6 探针中位数 |
| 500 tok | 99.5K | 写代码 + 工具结果 |
| 837 tok | 167K | 用户真实写代码会话 |

Codex 截图里的 250K 前缀，按 500 tok/轮算是 **99.80%**；hiq 在同一个
250K 前缀上会是同一道算术。**不是两套实现，是两个前缀长度。**
