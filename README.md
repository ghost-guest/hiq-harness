# hiq-harness

自研 agent harness。Rust 核心 + Go 插件层。
基于 69 个开源 harness 项目的源码调研（见 `IMPLEMENTATION.md`）。

核心原则：**日志是事实，其余都是投影。**

> **接手先读 [`docs/HANDOFF.md`](docs/HANDOFF.md)** —— 方案全文、已验证的证据、
> 四条事故规则、已知缺口与优先级都在那一份里。

## 状态：七层库已实现；orbit 桌面接入中

> 七层机制在库和 CLI 路径有测试证据；桌面主路径的接入进度与验收以
> [`docs/ROADMAP.md`](docs/ROADMAP.md) 为准，不要把下表当成"app 里已全部生效"。

| 层 | 内容 | 测试 |
|---|---|---|
| L0 事件日志 | append-only + seq、组提交、投影、uncertain 阻塞 | 6 |
| L1 主循环 | 不设硬上限、末轮禁工具留定义、真实工具调用 | — |
| L2 守卫 | 失败熔断、三级阶梯、只读螺旋 | 13 |
| L3 上下文 | 预算校准、三段式降级、摘要校验、**缓存优化** | 47 |
| L4 记忆 | 准入、封口、配额棘轮、睡眠整合、RRF 检索 | 18 |
| L5 持久化 | 收据、检查点、租约围栏、拒绝交出失效状态 | 15 |
| L6 编排 | SOP 五节点 DAG、人工网关、前置能力 | 21 |
| L7 扩展 | 策略链、作用域覆盖规则、系统提示只追加 | 24 |
| Go 插件 | JSON-RPC over stdio | — |

**433 个测试全部通过。**

## 桌面（orbit 主线）

UI 主线是 `apps/orbit`（GPUI，以 orbit 为根基二开）；`crates/desktop`
已冻结，不再作为产品入口。计划与验收见 [`docs/ROADMAP.md`](docs/ROADMAP.md)。

```bash
# 构建 hiq.app（release；PROFILE=debug 可跳过 release 编译）
bash scripts/bundle-macos.sh

# 起 hiq-proxy + 引擎 + harnessd，并以 .app 方式启动
PACKAGED=1 bash scripts/run-hiq.sh

# 直接跑二进制（调试 UI 时更快）
bash scripts/run-hiq.sh
```

`PACKAGED=1` 用 macOS 的 `open --env` 把内核环境变量注入 .app；
app 退出后脚本会清理代理和引擎。产物在 `dist/hiq.app`；界面日志在
`$HIQ_STATE/app.log`（默认 `~/.hiq/app.log`），闪退先看这里。

## 手机连接

同一套内核，桌面和手机都是客户端（参考 Cindy 的 host 架构）。

```bash
HARNESS_WORKDIR=/path/to/project ./target/release/harness --dir .harness serve --port 7788
# 手机（同局域网）
./target/release/harness serve --bind 0.0.0.0 --port 7788
```

架构与协议见 [`docs/MULTI-DEVICE.md`](docs/MULTI-DEVICE.md)。

## 流式输出

后端提供 SSE 端点 `POST /run/stream`，标准 W3C Server-Sent Events：

```
event: start
event: step       ← 每步即时推送
event: tool
event: tool_done
event: text
event: done
```

## 已接入真实流程的部分

不只是库，`run` / `sop` / `plugin` 命令都真的用上了：

| 层 | 在 run 流程里做什么 |
|---|---|
| L0 日志 | 每次工具调用与结果都落盘，可 replay |
| L2 守卫 | 只读螺旋、失败熔断、三级阶梯实时生效 |
| L3 上下文 | token 校准、三段式降级、缓存 miss 归因 |
| **L4 记忆** | 开场按任务召回并注入，完成后写回（跨会话可召回） |
| **L5 持久化** | 收据先落盘再执行；uncertain 阻塞；每轮存检查点 |
| **L6 编排** | `harness sop` 跑真实 DAG，Script 节点不调模型 |
| **L7 扩展** | `harness plugin call` 通过 JSON-RPC 调用 Go 子进程 |

## 快速开始

```bash
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
cargo build --release
cargo test
```

## Agent 标识（Magpie / provider 侧）

Magpie 用量面板里的 `Mozilla` **不是 curl，也不是浏览器**，而是 codewhale
引擎在 `engine/src/client.rs` 里硬编码的 `User-Agent`：

```
Mozilla/5.0 (compatible; codewhale/<version>; +https://github.com/codewhale-hq/CodeWhale)
```

`scripts/run-hiq.sh` 会启动一个本地 `hiq-proxy`（`axum + reqwest`，流式透传
SSE），把 provider 请求的 `User-Agent` 统一改写为 `hiq/<version>`，再用
`CODEWHALE_BASE_URL` 把引擎指向这个代理。用面板确认：

```bash
bash scripts/run-hiq.sh

# 另开终端：agent / agentName 应为 hiq
curl -s 'http://127.0.0.1:3425/v1/magpie/usage/requests?limit=1'
```

CLI 直连走 aimux 的 per-call header，也使用同一个 `hiq/<version>` 标识。
代理健康检查：`GET http://127.0.0.1:<proxy-port>/__hiq/health`，返回里的
`requests` 是已代理请求数；`proxy.log` 每个请求一行。

### D4 的唯一例外：按会话注入 `x-session-affinity`

项目仍然不在 Cargo 层链接引擎，也不 vendored 引擎；但为了修复缓存命中率，
接受了一个**最小引擎补丁**：在 `start_turn` 等处按 Runtime thread id 注入
`x-session-affinity`。原因是不改引擎就无法区分「首条 prompt 相同」的两个
线程，这是协议层信息缺失；做法照搬 OpenCode 的
`x-session-affinity: <sessionID>`，不是自发明。

补丁、来源、应用与验证方式见 `docs/ENGINE-PATCH.md`。除这 3 处注入外，
仍遵守 D4。

排障：如果 Magpie 又显示 `Mozilla`，先看 `proxy.log` 有没有本次请求。
没有就说明引擎根本没走代理——最常见的原因是同一个 `CODEWHALE_HOME`
还有旧引擎活着，macOS 的 `SO_REUSEPORT` 会让新旧进程共享端口，请求被
随机分给旧进程。`run-hiq.sh` 现在会先清理该 home 的 runtime owner，
并在启动后校验端口监听者必须是新引擎 PID，不满足就直接报错退出。

## 真实运行

```bash
# 测连通性
./target/release/harness ping

# 跑任务（默认 Magpie 渠道）
./target/release/harness run "修复 bug 并验证" --workdir /path/to/project

# 指定推理档位
./target/release/harness run "任务" --effort medium
./target/release/harness run "任务" --effort xhigh

# 更早降级工具结果（压小缓存 miss）
./target/release/harness run "任务" --clip-aggressive

# SOP 编排
./target/release/harness sop build-test --workdir /path
./target/release/harness sop fix-bug --workdir /path

# 记忆
./target/release/harness mem stats
./target/release/harness mem add "项目用 rust + go" --kind decision
./target/release/harness mem search "数据库"
./target/release/harness mem forget "某条记忆"

# 持久化
./target/release/harness pending          # 查看未决副作用
./target/release/harness resolve <id> --verdict rerun|abandon
./target/release/harness resume           # 查看检查点

# 插件
./target/release/harness plugin list plugins
./target/release/harness plugin call plugins echo "hello"

# 诊断缓存
HARNESS_TRACE_CACHE=1 ./target/release/harness run "任务"
```

## 推理档位

**支持 7 档**：`none` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max`。

Magpie 上 `auto/deepseek-v4.1-flash` 只支持 `low` / `high` / `max`，
其余档位会**映射到最近的受支持档位**，且映射结果始终打印：

```
推理档位: 请求 medium → 实际 low
  (上游只支持 low/high/max，medium 映射为 low)
```

| 请求 | 实际 | 理由 |
|---|---|---|
| medium | low | 等距取较低（保守） |
| xhigh | high | 等距取较低（保守） |

实测 `medium` 与 `xhigh` 在 DeepSeek 后端**不是独立档位**（推理量差异在噪声内）。
详见 `docs/CACHE-BENCHMARK.md`。

## 缓存命中率

| 场景 | 命中率 |
|---|---|
| 长会话稳态（排除首轮） | **96.9%** |
| 长会话总命中 | 87.4% |
| 真实任务（默认裁剪） | 65.1% |
| 真实任务（激进裁剪） | **79.6%** |
| Deva 对照（44 万 token） | 99.9% |

**稳态 96.9% 与 Deva 同量级。** 差距来自上下文规模：Deva 44 万 token 里新增只占 0.09%，
测试上下文 6.5 千 token 里新增占 1-3%。

### 会影响缓存的因素（实测）

| 因素 | 影响 |
|---|---|
| `reasoning.effort` 首次出现或值变化 | 命中归零，之后恢复 |
| `tools` 数组顺序变化 | **命中归零** |
| system prompt 改动 | 命中归零 |
| `max_tokens` / `temperature` / 字段顺序 | 无 |

**不要动态改 system prompt、增减工具、中途切换 effort** —— 这三个都会重建缓存。

### 优化措施

- **三段式裁剪**：大 tool 结果裁到 8k（默认）或 2k（激进）字符
- **缓存健康度监控**：`CacheStats` 提供总命中率、稳态命中率、退化告警
- **档位映射可观测**：请求值与实际值都打印，不静默降级

## 目录

```
crates/
  core/         L0 事件日志 + L1 主循环
  guards/       L2 守卫
  context/      L3 预算、三段式降级、摘要校验、缓存优化、档位映射
  memory/       L4 记忆
  persist/      L5 收据、检查点、租约
  orchestrate/  L6 SOP DAG 编排
  plugin/       L7 扩展宿主与策略链
  desktop/      GPUI 原生桌面（纯 Rust）
  cli/          可执行入口
                  ├─ llm.rs / tools.rs   真实模型与工具
                  ├─ durable.rs          L5 持久化会话（kiso 六契约）
                  ├─ memory.rs           L4 项目记忆
                  ├─ sop.rs              L6 编排执行器
                  ├─ host.rs             L7 插件宿主
                  ├─ server.rs           手写 HTTP + WebSocket
                  ├─ host_service.rs     设备注册与通道鉴权
                  ├─ rest.rs / routes.rs REST 端点
                  ├─ exec.rs            任务执行端点（/run 真实执行）
                  ├─ server.rs           手写 HTTP + WebSocket
                  └─ wire（在 core）     多端协议（Cindy device-link）
plugins/        Go 插件（JSON-RPC over stdio）
vendor/gpui/    vendored GPUI（参考 orbit 的做法）
scripts/        打包脚本
docs/           实测报告与架构说明
```

## 设计要点

**日志是事实。** 模型看到的消息是事件日志的纯函数。

**不要每条事件 fsync。** 组提交实测把吞吐从 26.8 提到 250 runs/s。

**守卫的难点是不杀合法长任务。** 只对「相同的失败」熔断，指纹必须含结果。

**不确定的副作用必须阻塞。** `uncertain` 绝不静默重试。

**记忆失效则拒绝交出状态。** 恢复出的状态若建立在过期记忆上就是错的。

**扩展：项目级不能覆盖内建。** clone 下来的仓库不该替换 CLI 的行为。

**缓存：前缀必须冻结。** 见 `docs/CACHE-BENCHMARK.md`。

详见 `IMPLEMENTATION.md` 与 `AGENTS.md`。
