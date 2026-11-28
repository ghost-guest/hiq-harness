# 缓存命中率实测报告

> 测试日期：2026-11-15
> 渠道：Magpie 中继 `http://127.0.0.1:3425/v1`
> 模型：`auto/deepseek-v4.1-flash`
> 对照：Deva 本机实测 99.9%（442,915 prompt / 442,496 cached）

## 2026-11-22 22:xx 基线修正：55.7% 是三种会话混在一起

完整方案见 `docs/CACHE-ARCHITECTURE.md`；全量调研见
`docs/research/CACHE-RESEARCH-MATRIX.md`。下面 19:xx / 15 日的结论保留作证据，
但不要再把 affinity 当成 99% 的主方案。

`~/.config/magpie/usage.jsonl`，`agent == "hiq"`：

| 分组 | 请求 | token | 命中率 |
|---|---:|---:|---:|
| 全部 | 233 | 3.57M | 55.70% |
| 旧会话 `session=None` | 174 | 1.40M | 54.56% |
| 旧会话 `session="hiq"` | 17 | 177K | 56.77% |
| 新 per-thread 会话稳态 | - | - | 98.3–98.4% |
| 每会话首轮 | - | 8.0% | 16.01% |

新线程稳态已经接近 99%；拉低总均值的是旧会话的 deployment 漂移和每个会话的
首轮冷启动。抓包显示首轮整包 32.6KB 中 system+tools 占 31.1KB（95.5%），
但 system 末尾仍挂着会话环境（约 126B），而 tools 排在 system 之后——这 126B
变化就会作废整个工具目录。

因此本轮修复不是再调 affinity，而是把请求布局改成：

```text
system(G) → tools(T) → session(S) → history(H) → dynamic tail(D)
```

验证脚本：`python3 scripts/prefix-audit.py`。

## 2026-11-22 现场回归：路由漂移才是 0% 的主因

### 证据

Magpie 的 `~/.config/magpie/usage.jsonl` 记录了实际 upstream：

| 本机时间 | provider | `served` | prompt | cache_read |
|---|---|---|---:|---:|
| 12:47:02 | xinxinyuntu | `deepseek-v4.1-flash-1017` | 8199 | 0 |
| 12:47:14 | xinxinyuntu | `deepseek-v4.1-flash-1017` | 9639 | 0 |
| 12:47:21 | xinxinyuntu | `deepseek-v4.1-flash-1017` | 14174 | 8192 |
| 12:47:30 | xinxinyuntu | **`deepseek-flash`** | 15457 | 0 |
| 12:47:36 | xinxinyuntu | `deepseek-v4.1-flash-1017` | 17142 | 0 |
| 12:47:46 | xinxinyuntu | **`deepseek-flash`** | 19614 | 15360 |
| 12:47:52 | xinxinyuntu | `deepseek-v4.1-flash-1017` | 21400 | 0 |
| 12:47:57 | xinxinyuntu | **`deepseek-flash`** | 23798 | 0 |

同一个 hiq 会话里，`served` 在 `deepseek-v4.1-flash-1017` 与
`deepseek-flash` 之间来回切；所有 0% 行都落在切换后的请求上。
两行有命中（57.8% / 78.3%）正好是切回同一 deployment 之后。

同一时间的 hiq 请求 `session` 全是 `null`，而 Codex 请求带
`session`（thread id）。Magpie 的 `affinity.json` 按
`<session>|<deployment>` 记录亲和；没有 session，路由层就没有理由
把同一会话钉在同一个 upstream。

**结论：不是压缩、不是工具结果回填，也不是 UI 把缺失 usage 当 0。
是请求前缀的“模型/部署”这一维在每次请求间变化。** DeepSeek 的前缀缓存
按「模型 + 账号 + 完整字节前缀」匹配，模型一跳，前面几万 token 全部作废。

### 修复

1. **引擎按 Runtime thread id 注入 `x-session-affinity`**
   - 常量 `hiq` 会让 Magpie 把所有 hiq 线程看成同一个会话：旧线程的粘性
     会污染新线程，首条 prompt 相同的两个线程也无法区分。
   - 采用 OpenCode 已验证的做法（`packages/opencode/src/session/llm/request.ts`
     发 `x-session-affinity: <sessionID>`）：在 Codewhale 引擎的
     `start_turn_with_narrowing_for_caller()`、`resolved_route_for_thread()`、
     `current_runtime_route()` 注入 **Runtime thread id**。
   - 关键点在 `start_turn`：`route.preflight_async()` 会从 `cfg_snapshot`
     重建 HTTP client，header 必须落在 snapshot 上，否则预检请求会丢。
   - `hiq-proxy` 只在**入站没有该头**时兜底，绝不覆盖引擎/上游显式值。
   - 补丁与复现方式：`docs/ENGINE-PATCH.md`、
     `docs/patches/codewhale-session-affinity.patch`。
   - 受控实测（2026-11-22，两个线程首条 prompt 完全相同）：

     ```text
     T1 第一轮 -> thr_832e0ec7780343c4a06c9f6bf82ac046
     T2 第一轮 -> thr_6932210c15084563b23b562eb679263a
     T1 第二轮 -> thr_832e0ec7780343c4a06c9f6bf82ac046
     ```

     复现命令：`python3 docs/patches/verify-session-affinity.py --engine
     /tmp/kh/codewhale/target/debug/codewhale`。

   - **生产链路实测**（2026-11-22 19:34，`~/.config/magpie/usage.jsonl`）：

     ```text
     T1 thr_ccdfb615caf74339808ccde4b4e73b6a  cache_read=0     in=8077
     T2 thr_5c3a8722d3f64f63900f044d33270ea8  cache_read=0     in=8077
     T1 thr_ccdfb615caf74339808ccde4b4e73b6a  cache_read=8064  in=115
     ```

     两线程首条 prompt 相同、`session` 不同；同线程 `served` 稳定为
     `opencode-go/deepseek-v4.1-flash`，第二轮命中 8064/8077（≈99.8%）。
2. **项目记忆不再覆盖 system prompt**
   - 之前 `harnessd` 把 `[项目记忆]` 塞进 `CreateThreadRequest.system_prompt`，
     Codewhale 因此设置 `system_prompt_override`，把完整 coding prompt、
     AGENTS.md、skills 全部替换成 788 字节的记忆块（Magpie `up_parts.system`
     实测只有 788 字节）。
   - 现在记忆只作为**首条 user 消息**发送；system/tools 前缀恢复为引擎的
     稳定字节，历史只追加。
3. **usage 归一化**
   - 引擎的 `input_tokens` 是整段 prompt，Orbit 的命中率公式却按
     `input`=未缓存部分计算。直接透传会把 57.8% 显示成 36.6%。
   - `orbit_compat` 现在优先用 `prompt_cache_miss_tokens`，缺失时仅在
     `input_tokens >= cached` 时做差，兼容 Anthropic 风格。
4. **可归因日志**
   - 每条 usage 写进 `timebus.ndjson`：`input_tokens`、`cached_tokens`、
     `miss_tokens`、`hit_rate`、`thread`、`model`、`effort`。
   - 查询：`jq -c 'select(.kind=="usage")' <workspace>/.harness/clients/*/timebus.ndjson`

### 复测方法

```bash
# 1. 确认代理在跑（health 里的 session_affinity_prefix 只是兜底前缀，
#    实际 key 由显式 session id 或模型/首条用户消息派生）
PROXY=$(cat ~/.hiq/proxy.addr)
curl -sS "$PROXY/__hiq/health" | jq .session_affinity_prefix

# 2. 端到端验证按线程隔离（起临时 capture + 引擎）
python3 docs/patches/verify-session-affinity.py \
  --engine /tmp/kh/codewhale/target/debug/codewhale

# 3. 看 Magpie 实际落在哪个 deployment
jq -c 'select(.agent=="hiq") | {t,provider,served,session,cache_read,in}' \
  ~/.config/magpie/usage.jsonl | tail -20

# 4. 看 hiq 自己的归因
jq -c 'select(.kind=="usage") | {input_tokens,cached_tokens,hit_rate,model,effort}' \
  <workspace>/.harness/clients/*/timebus.ndjson | tail -20
```

**注意**：2026-11-22 14:46 实测 `xinxinyuntu/deepseek-v4.1-flash-1017`
连续 502（`upstream_empty_response`），而 `opencode-go/deepseek-v4.1-flash`
连续 3 次正常且 `served` 稳定。若 affinity 仍落到不稳定的 provider，
可临时把引擎 `config.toml` 的 model 固定为 `opencode-go/deepseek-v4.1-flash`。

## 结论

**稳态命中率 96.9%，与 Deva 的 99.9% 同量级。**
差距不在实现，而在上下文规模这个物理因素。

| 场景 | 命中率 |
|---|---|
| 长会话稳态（排除冷启动） | **96.9%** |
| 长会话总命中 | 87.4% |
| 真实 agent 任务（默认阈值） | 61-64% |
| Deva（44 万 token 长会话） | 99.9% |

## 优化措施与出处

**本报告的每条措施都来自调研过的开源项目，没有自创设计。**

### 1. 三段式降级（来自 Deva 实测）

`harness_context::ToolResultTier`：`Full` → `Summary` → `DiskRef`

Deva 的实测数据：802 个工具结果里 **21% 已降到第三档**。
它的 DiskRef 文案是（从 `~/.deva/data/chats/*.json` 提取的原文）：

```
[较早的工具结果已清理以节省上下文] 原结果 17,572 字符，已保存到：
<path>。需要时用 read_file 查看；文件、搜索类结果也可以重新调用工具获取最新内容。
```

**关键点：文案必须给出「怎么取回来」的指引。** 早期我漏了这句，
模型看到降级结果后不知道该用 `read_file` 去读，导致任务跑不完。

### 2. 内容寻址去重（来自 Deva）

Deva 的 `checkpoints/<sid>/` 下文件名是**内容哈希**，
同一产出物只存一份。早期我按 `call_id` 命名，
同一文件被读 5 次就存 5 份（实测 5 个 12638 字节的文件）。
改成内容哈希后只存 1 份。

### 3. 缓存 miss 必须可归因（来自 Codewhale）

`codewhale-hq_Codewhale/docs/CACHE.md` 的铁律：

> **After session start, the system prompt and tool catalog are frozen bytes.
> History only grows. A cache miss is allowed only when we can name why.**

它的 `PrefixStabilityManager` 记录每次变更原因，通过 `/cache stats` 报告。

我照此实现 `harness_context::cache::CacheStats`：

| API | 作用 |
|---|---|
| `record(...)` | 记录一次请求，返回 miss 归因 |
| `MissReason::ColdStart` | 冷启动（预期内） |
| `MissReason::NewContent { added_tokens }` | 正常增长（预期内） |
| `MissReason::HeaderChanged { field }` | **header 被改动（应修）** |
| `MissReason::Unexplained` | **无法归因（应查）** |
| `avoidable_misses()` | 列出本可避免的 miss |
| `report()` | 对应 Codewhale 的 `/cache stats` |

### 4. header 冻结（来自 Codewhale）

`HeaderFingerprint` 记录 system / tools / reasoning 三项指纹，
对比后能指出具体哪个字段变了。

## 关键发现

### 前缀稳定时命中率极高

```
轮1: prompt=  6315 cached=     0 命中=  0.0%   ← 冷启动
轮2: prompt=  6343 cached=  6144 命中= 96.9%
轮3: prompt=  6371 cached=  6144 命中= 96.4%
...
轮10: prompt= 6567 cached=  6400 命中= 97.5%
```

### 不影响缓存的因素（实测）

| 因素 | 影响 |
|---|---|
| `max_tokens` 变化 | 无 |
| `temperature` 变化 | 无 |
| JSON 字段顺序 | 无 |
| 追加 assistant / user 消息 | 无 |

### 会影响缓存的因素（实测）

| 因素 | 影响 |
|---|---|
| `reasoning.effort` 首次出现 | 命中归零，之后恢复 97.6% |
| `reasoning.effort` 值变化 | 短暂归零，之后恢复 |
| `tools` 数组顺序变化 | **命中归零** |
| system prompt 任何改动 | 命中归零 |

**这就是 header 冻结原则的实测依据。**

### 缓存 TTL 至少 2 分钟

```
建缓存: 96.0%  →  +20s: 96.0%  →  +60s: 96.0%  →  +120s: 96.0%
```

### 真正拉低命中率的是「大 tool 结果首次回填」

```
轮1 建前缀:      prompt=  344 cached=    0 命中= 0.0%
轮2 工具调用:    prompt=  410 cached=  256 命中=62.4%
轮3 大结果回填:  prompt= 5195 cached=  384 命中= 7.4%   ← 杀手
轮4 继续:        prompt= 5215 cached= 4992 命中=95.7%
```

**新增的 4700 token 在首次出现时物理上不可能命中。** 任何 harness 都一样。
Deva 的 99.9% 能成立，是因为它已积累 44 万 token，新增只占 0.09%。

## 推理档位实测

Magpie 上 `auto/deepseek-v4.1-flash` 声明：**`low` / `high` / `max`**（无 medium、无 xhigh）。

### 五个档位名都被接受，但只有三个是真档位

用多步推理题测 6 次取中位数：

| 档位 | 推理 token 中位数 | 相对 low |
|---|---|---|
| low | 5,569 | 1.00x |
| medium | 5,603 | 1.01x |
| high | 5,660 | 1.02x |
| xhigh | 4,312 | **0.77x** |
| max | 6,242 | 1.12x |

**`medium` 和 `xhigh` 的差异在噪声内**（xhigh 甚至比 low 低）。
它们是 OpenAI 风格档位名，DeepSeek 后端不识别，只是没报错。

### 映射方案（`harness_context::effort::plan_effort`）

按「向最近档位取整，等距取较低（保守）」：

| 请求 | 实际 | 理由 |
|---|---|---|
| medium | low | 距离 1，等距取低 |
| xhigh | high | 距离 1，等距取低 |

映射结果**始终打印**，不会静默降级：

```
推理档位: 请求 medium → 实际 low
  (上游只支持 low/high/max，medium 映射为 low)
```

## 能不能达到 99.9%

**能，但需要三个条件：**

1. **上下文足够大**（几十万 token）—— 新增占比才会小到可忽略
2. **前缀绝对稳定** —— system / tools / reasoning 全程不变
3. **避免大 tool 结果** —— 或用三段式降级压小单次新增

长会话稳态实测 **96.9%**，与 Deva 的 99.9% 差距来自上下文规模：
Deva 44 万 token 新增占 0.09%，测试上下文 6.5 千 token 新增占 1-3%。

按比例推算，上下文达到 44 万 token 且前缀稳定时，会自然逼近 99%+。

## 使用建议

```bash
# 长任务用默认阈值
harness run "任务" --effort high

# 想更早降级（摘要 500 / 磁盘 1500 字符）
harness run "任务" --effort high --clip-aggressive

# 诊断缓存：每次 miss 都会给出原因
HARNESS_TRACE_CACHE=1 harness run "任务" --effort high
```

**不要做的事**：动态改 system prompt、动态增减工具、中途切换 effort 档位。
