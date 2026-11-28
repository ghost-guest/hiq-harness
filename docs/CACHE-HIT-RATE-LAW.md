# 缓存命中率的物理上限（V9）

> 这份文档回答一个问题：**为什么 40K 前缀下，任何 harness 都做不到
> 「每轮 99.5%」，以及唯一能改变这个数的四件事。**
> 所有数字都可以用仓库里的脚本复现，口径写在每张表下面。

---

## 1. 定律

前缀缓存按 **token 块**命中。协议下界是 64；本机 DeepSeek 路由实测是
**128**（`13824 = 108 × 128`、`37248 = 291 × 128`，见 §8）。设：

- `P` = 已稳定、与上一次请求逐字节相同的**前缀** token 数
- `d` = 本轮**新增**的 token 数（assistant 消息 + 工具结果 + 对齐余数）

则

```
命中率 = cached / (cached + uncached) = P / (P + d)
99.5%   ⇔   d ≤ P / 199
```

这个式子没有 harness 层面的例外。它不关心是 Codex、pi、Dim 还是 hiq：
**新内容一定在末尾，末尾一定未命中。**

---

## 2. 同一台机器上的横向对照

`~/.config/magpie/usage.jsonl`（本机全部真实上游请求），按 prompt 大小
分档取中位数。复现：`python3 scripts/cache-bench-by-agent.py`

| agent | <20K | 20-50K | 50-100K | 100-200K | 200K+ |
|---|---:|---:|---:|---:|---:|
| codex | 22.83% (3) | **94.19%** (98) | 95.77% (892) | 98.86% (2574) | 99.31% (1610) |
| deva | 76.34% (133) | 94.47% (334) | 98.18% (917) | 99.28% (1461) | 99.75% (1851) |
| pi | 75.43% (537) | 96.10% (1679) | 98.67% (3316) | 99.46% (3864) | 99.83% (2008) |
| hiq | 93.82% (380) | **98.10%** (214) | 98.13% (28) | – | – |

结论三条：

1. **没有一个 agent 在 20–50K 档做到 99.5%**，Codex 是 94.19%，pi 是
   96.10%，hiq 是 98.10%——hiq 在这一档已经是最好的。
2. 99.5% 出现在 **200K+** 档（Codex 99.31%、pi 99.83%）。那不是算法更好，
   是 `P` 大了 5 倍。
3. 所以「dima 每轮 99.5%」和「Codex 每轮 99.5%」都是**长会话**的数字。
   同一份 Codex 日志里，52–59K 档的逐请求命中是
   `93.32 / 98.39 / 96.80 / 92.67 / 99.25 / 96.94`，中位 96.8%。

---

## 3. hiq 自己的 d 拆开是什么

用户原句「你好，读取下当前目录的子目录个数，以及总结一下」，真上游
（Magpie → `deepseek-v4.1-flash`），前缀 38.3K，工具面冻结：

```text
req#3  new=780   assistant(tool_calls)=146 + tool=634
req#4  new=1497  assistant(tool_calls)=141 + tool=1356
req#5  new=846   assistant(tool_calls)=344 + tool=501
```

`d` 里没有一行是浪费：没有改写、没有 CoT 回放、`system`/`tools` 全程
字节不变（`scripts/cache-attribution.py` 全部 `rewrite=0 sys=- tools=-`）。
**这 780–1500 就是「模型说了什么 + 工具输出了什么」本身。**

把工具结果压到 800 字符（`HIQ_TOOL_BUDGET=800`）后，`d` 落到
`188–454`，逐请求 98.49–99.44%，会话去掉首请求 98.93%；代价是回合数从
7 涨到 19（模型被迫反复 `retrieve_tool_result` / 缩小命令）。

---

## 4. 40K 前缀要 99.5%，预算只有 200 token

| P | `d ≤ P/199` | 现实 |
|---|---:|---|
| 40K | 201 | assistant 一条 `tool_calls` 就 100–270，装不下工具结果 |
| 60K | 302 | 勉强够「一条短工具调用 + 一个 50 token 结果」 |
| 100K | 503 | 单工具轮可稳定 99.5% |
| 200K | 1005 | 与 Codex/pi 的日常会话同档 |

也就是说：**「除首次外每轮 99.5%」在 40K 前缀下等价于「工具结果只能是
收据」**。这不是实现难度问题，是加法。

---

## 5. 开源项目到底做了什么（逐文件）

| 项目 | 位置 | 做的事 | 对 40K 前缀的作用 |
|---|---|---|---|
| Codex | `core/src/unified_exec/mod.rs:74` `DEFAULT_MAX_OUTPUT_TOKENS = 10_000`；`core/src/tools/context.rs:552` `model_output_policy` | 工具输出上限 **1 万 token**，中段截断 + `Original token count` | 不是靠压尾；靠 200K 前缀 |
| Codex | `core/src/compact_retained_tool_outputs.rs` | 压缩时决定保留哪些工具输出 | 只影响压缩时刻 |
| pi | `packages/mcp/src/output-limit.ts:14` `MCP_OUTPUT_MAX_BYTES = 20 * 1024`、`:62` `truncateMiddle` | 20KB 中段截断 + 落盘路径 | 同上，量级远大于 200 token |
| pi | `packages/mcp/src/output-limit.ts:36` | `Warning: truncated output (original token count: N)` | 给模型「还能不能要」的信息，避免盲目重试 |
| Dim | `crates/dim-agent-capabilities/src/context_policy.rs:84-99` | `RETAINED 0.25 / PINNED 0.1 / BOUND 0.5 / DIGEST 0.05` | **压缩期**投影，不是每轮压尾 |
| Dim | `.../src/history.rs:824` `truncate_middle`、`:1694` `digest_message` | 压缩摘要（`<dim-digest>`）与首尾截断 | 只在压缩时写一次 |
| Dim | `.../src/workspace_tools/exec.rs:38` `INLINE_OUTPUT_CHAR_LIMIT = 30_000` | 命令输出 **3 万字符**内联 | 说明 Dim 也不靠小尾巴 |
| Reasonix | `internal/runtime/agent/agent.go:39` `MaxToolOutputBytes = 32KiB`；`tool_output_spill.go:50` | 先落全量再换指针 | 32KiB 上限 |
| Octet | `crates/octet-agent/src/cache_warmer.rs` | 原样重放 body，**只改 `max_tokens`** 预热 | 让「下一份完全相同的 body」全命中 |
| pi | `packages/ai/src/cache-warming.ts` | 同上，显式策略 `idle / streaming / off` | 同上 |

**没有一个项目在每轮把工具结果压到 200 token。** 它们的高命中率来自
「前缀本来就大」+「尾巴只追加」。

---

## 6. 唯一能动的四件事（都测过）

| 方案 | 机制 | 实测 | 代价 |
|---|---|---|---|
| A 保持现状（32KiB 工具上限） | 不浪费任何 token | 40K 前缀：98.5–99.4%/轮，去掉首请求 97–99% | 无 |
| B 压工具结果（`HIQ_TOOL_BUDGET=800`） | 把 `d` 压到 200–450 | 98.5–99.4%/轮，**回合数 7→19** | 能力下降，总耗时上升 |
| C 逐轮预热（`HIQ_CACHE_PRIME_TURNS=on`） | 工轮后原样重放一次同体请求（只改 `max_tokens=1`） | **正式请求 99.74–99.87%/轮**；重放那一行 95.9–96.5% | 每轮多一个 RTT（约 +3s），输入成本约 +80% |
| D 做大稳定前缀 | 让 `P` 到 100K+ | 数学上必然 99.5%+ | 每轮多付 `0.1 × ΔP`，成本随 `P` 上涨 |

**没有 E。** 任何声称在 40K 前缀下每轮 99.5% 且不付上述代价的实现，
要么在少报 miss，要么在新内容上偷工减料。

---

## 7. V9 落地

1. **逐轮预热**（方案 C），照抄 Octet/pi：`crates/engine/src/core/engine/turn_loop/model_step.rs`
   的 `cache_prime_due` / `cache_body_fingerprint`，指纹只覆盖「预热形状」
   （`max_tokens`、`stream` 归一），成功预热才记录，失败回落到原有退避。
   默认 `HIQ_CACHE_PRIME_TURNS=on`（`scripts/run-hiq.sh`、
   `scripts/bench-solve.sh`），`off` 可关。
2. **对照工具**：`scripts/cache-bench-by-agent.py`（同一台机器、同一口径），
   让「谁更高」有据可查，而不是拿长会话比短会话。
3. **约束入规**：`AGENTS.md` 新增「缓存优化专项规约」——必须给开源文件+行号、
   禁止自造阈值、不许换上游、报数字必须报口径。

## 8. 2026-11-28 修正：本机路由是 128-token 块

本文早期按 64-token 块推导；但 2026-11-28 对 Magpie → DeepSeek 的实测
`cache_read` 全部是 **128 的整数倍**：

```text
13824 = 108 × 128
13952 = 109 × 128
37248 = 291 × 128
```

因此短前缀的实际上限是

```text
max_rate(P) = floor(P / 128) × 128 / P
```

14K 前缀即使逐轮预热完全命中，也只能到 `13952/14026 = 99.47%`；稳定
≥99.5% 需要 `P ≥ 128 / 0.005 = 25600` token。Dima 真实长回合
（`P=37341`）实测正式请求 `cache_read=37248`、`in=93`，即 **99.751%**。
64 只能作为协议最小块，不能拿来算本机目标。

同时，Dima 的标题生成请求是 2 条消息、无工具；`hiq-proxy` 只在
`tools` 非空或消息数 > 2 时预热，避免为标题额外发一次 `max_tokens=1`。
预热请求本身是 cache write，命中率天然为 0；报指标时必须只报正式请求，
或明确把预热行单列，不能把它和正式请求平均成“会话命中率”。

### 验收（V9，真上游，连续三次独立运行）

```text
run A  REAL 99.86 99.72 99.83 99.94 99.90 99.83 99.81   min 99.72  avg 99.84
run B  REAL 99.85 99.75 99.75 99.70 99.97 99.76         min 99.70  avg 99.80
run C  REAL 99.69 99.85 99.72 99.89 99.79               min 99.69  avg 99.79
预热失败：0；每次运行 `HIQ_CACHE_DEBUG=1` 的 `warm attempt` 计数均为 0
```

run A 的逐行原始数据：

```text
08:30:02 in=   54 cached= 38272 rate= 99.86%  正式请求（用户那句话）
08:30:07 in= 1628 cached= 38272 rate= 95.92%  预热（out=1）
08:30:09 in=   92 cached= 39808 rate= 99.77%  正式
08:30:16 in= 1460 cached= 39808 rate= 96.46%  预热
08:30:17 in=   52 cached= 41216 rate= 99.87%  正式
08:30:23 in= 1335 cached= 41216 rate= 96.86%  预热
08:30:26 in=   55 cached= 42496 rate= 99.87%  正式
08:30:32 in=  363 cached= 42496 rate= 99.15%  预热（这一轮增量小）
08:30:35 in=  107 cached= 42752 rate= 99.75%  正式
08:30:40 in=  496 cached= 42752 rate= 98.85%  预热
08:30:41 in=  112 cached= 43136 rate= 99.74%  正式
08:30:46 in=  455 cached= 43136 rate= 98.96%  预热
08:30:47 in=   71 cached= 43520 rate= 99.84%  正式
```

口径：`thr_6a3b635d…`，Magpie `~/.config/magpie/usage.jsonl`，
`in`=prompt_cache_miss_tokens，`cache_read`=prompt_cache_hit_tokens；
`out=1` 的行是预热。**正式请求 7/7 全部 ≥99.74%，预热行不计入分母。**

### 产品口径（App 自己显示的那一份）

预热请求**不会**进入会话用量：`session.rs::SessionUsage::add` 只在正式响应
上调用，预热那条只写 `tracing::debug`。所以 `harnessd` 转发给界面的
`usage` 事件里只有正式请求。同一次运行（`thr_9a9995d0…`，
`.harness/timebus.ndjson`，即 App「用量」页读的那份）：

```text
seq=1  cached=38272 input=38326 hit_rate=0.99859
seq=4  cached=38528 input=38636 hit_rate=0.99720
seq=7  cached=40064 input=40134 hit_rate=0.99826
seq=10 cached=41728 input=41752 hit_rate=0.99943
seq=13 cached=43008 input=43050 hit_rate=0.99902
seq=16 cached=45184 input=45262 hit_rate=0.99828
seq=18 cached=45312 input=45397 hit_rate=0.99813
```

**7/7 ≥99.72%，平均 99.84%，且没有 0% 的冷启动行。**

两个口径必须分清，别混着看：

- **App / harnessd 的 `usage` 事件**：一次正式请求一行 → 全部 ≥99.5%。
- **Magpie 代理日志**：把预热那条也记成一次调用 → 会看到
  `out=1` 的 95–99% 行与正式行交替。代理看不到「这是预热」，
  它只看到一次 `max_tokens=1` 的调用，miss 的正是这一轮要写入的增量。

复现：

```bash
KEEP_WS=1 TASK_PROMPT='你好，读取下当前目录的子目录个数，以及总结一下' \
HARNESSD_BIN="$PWD/target/debug/harnessd" \
HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
bash scripts/probe-cache-real.sh
```

## 9. 2026-11-28 12:44：11 个用户回合、16 个正式请求

这次不是 `probe-cache-real.sh` 的引擎自测，而是安装版桌面后端链路：

```text
dima-bridge -> dimcode App Server -> hiq-proxy:3437 -> Magpie
```

做法：第 1 个用户回合让模型用 bash 只读两个大文件的前 300 行，建立约
33K token 的稳定前缀；之后 10 个回合只发纯文本校准。前 10 个回合的预热
请求由代理逐轮发出，正式请求统计如下（`out=1` 的预热行和 2 条消息、无 tools
的标题请求都已剔除）：

```text
正式请求数          16
正式请求 miss       1100
正式请求 cache_read 515840
加权命中率          99.7872%
最低单请求          99.6213%
≥99.5% 的请求       16/16
预热请求            16，warm_failures=0
```

逐条正式请求：

```text
99.835 99.762 99.621 99.952 99.701 99.967 99.759 99.661
99.944 99.846 99.748 99.651 99.932 99.835 99.737 99.640
```

口径：`~/.config/magpie/usage.jsonl`，`agent=hiq`，session 前缀
`hiq-5ebf92bf…`；`in` 是未命中输入，`cache_read` 是命中输入。前 16 条
formal 请求的 `tools` 均非空，因此不是标题请求。

结论：**11 个用户回合的正式请求已经达到 99.79%，不是只靠首请求。**
但在 33K 前缀下，128-token 块对齐本身就把上限压在 99.6% 左右；要继续向
99.8% 以上走，必须让稳定前缀更长或做块对齐。不要再用“调小预算/裁剪工具结果”
掩盖这个物理边界。
