# AGENTS.md

本项目的开发约定。任何改动前先读这里。

## 第一原则：不许自发明（硬约束，最高优先级）

**这是项目铁律，每次都遵守。违反即为返工。**

任何功能——尤其是 UI、桌面、协议、算法——都必须：

1. **先调研**：在已调研的 69 个 harness 项目 + GitHub 全网里找做过这件事的
2. **做对比**：列出候选，比较成熟度、现代性、美观度、许可证
3. **挑最优**：选最符合的那个，**直接搬过来二开**
4. **记来源**：代码注释与文档写明「基于哪个项目、哪个文件、改了什么」

**明确禁止**：

- ❌ 自己从头写一个「差不多能用」的界面/组件/协议
- ❌ 凭直觉定阈值、造机制、设计交互
- ❌ 「先做个能跑的，以后再优化」——这个「以后」永远不会来
- ❌ 用「轻量」「零依赖」当借口自研

**做 UI/桌面时**：第一步必须是调研现有开源 UI 项目（如 shadcn/ui、Tremor、assistant-ui、Vercel AI Chatbot、Lobe Chat、Open WebUI 等），对比后搬最好的那套二开。**不允许手写 HTML+CSS 界面。**

**反例（我犯过的，两次）**：

| 自发明的 | 本该做的 |
|---|---|
| `ClipPolicy` 首尾保留截断 | 调研 Deva 的三段式 `ToolResultTier` |
| 手写 HTML+CSS 桌面界面（18KB 单文件） | 调研 shadcn/ui、assistant-ui 等成熟 UI 库，搬一套二开 |

**正例**：

- 只读螺旋 12/15 —— 天枢 `exploration-stall.ts:36`，照抄
- 三级阶梯 8/12/3 —— Raven `no_progress.py`，照抄
- 只对相同失败熔断 3 次 —— maka `tool-runtime.ts:369`，照抄
- 多端协议 —— Cindy `device-link-protocol/src/protocol.ts`，照抄
- 组提交 —— pi `group-commit.md`，照抄
- 逐轮缓存预热 —— Octet `cache_warmer.rs` + pi `packages/ai/src/cache-warming.ts`
  （"the ONLY semantic request change"：原样重放 body，只改 `max_tokens`），照抄

### 开发闭环（2026-11-29 追加，硬约束）

1. **用代码做规划。** UI、交互、协议改动先基于最合适的上游做 2–3 个可运行
   原型，录屏或截图给主人挑；不允许用抽象计划书代替可运行代码。
2. **代码库就是 Agent 的记忆。** 正确写法要固化成组件、测试、lint、示例和
   本文件；修复前先找现有模式，让“最容易的写法”就是正确写法。
3. **注释只留锚点。** 默认不写叙述性注释；只保留来源（项目 + 文件 + 行号）、
   原因、事故和反直觉说明。禁止用注释给临时补丁留后路。
4. **每个坏模式一条 lint。** 每次事故先加一条会红的规则，再修代码；只扫
   新增行，豁免必须带理由。新增规则要同时有正例和反例测试。
5. **全自动交付必须先有证据门禁。** 独立 verifier 会话、随机/变异测试、
   证据绑定当前 revision、仅 L6+ 自动合并、人工否决窗口、事后抽查，缺一
   不可启用。当前只有 Trust Ladder / ledger / `xtask mutate` 底座，自动合并
   尚未实现；默认仍由主人确认后合并。

## 缓存优化专项规约（硬约束）

命中率/缓存相关的任何改动，额外遵守下面四条，缺一即返工：

1. **必须先给出开源项目的文件+行号**。只写「参考了 Codex/pi/Dim」不算，
   要贴出具体实现位置（例如 Codex `core/src/tools/context.rs:552`
   `model_output_policy`、pi `packages/mcp/src/output-limit.ts:62`
   `truncateMiddle`）。找不到就说明没调研，不许动手。
2. **不许自造阈值**。预算、比例、截断长度只能来自：上游实现的常量、或由
   用户给的验收目标推导出的算式（推导过程必须写进 `docs/`）。两者都没有
   就先停下来问，不许「先试个数」。
3. **不许换上游、不许依赖中转的特殊能力**。只能改 harness/内核自己的行为；
   换渠道、依赖 Magpie/cc-switch 的私有字段都不算解决。
4. **报数字必须报口径**。哪个 session、含不含冷启动、逐请求还是会话累计、
   `in`/`cache_read` 从哪份文件读出来的，一起写上。只报一个百分比视为无效。

物理事实（改之前先算）：前缀缓存按 token 块命中（本机 DeepSeek 路由实测
128；64 只是协议下界），命中率 = `P / (P + d)`，`P` 是稳定前缀、`d` 是本轮新增。
`99.5%` ⇔ `P ≥ 199 × d`；块对齐上限见 `docs/CACHE-HIT-RATE-LAW.md` §8。
`docs/CACHE-HIT-RATE-LAW.md` 有推导和本机实测，任何「再调一调就能 99.5%」
的说法都必须先对这张表。

## 项目定位

自研 agent harness，个人使用。Rust 核心 + Go 插件层，桌面端后续用 Tauri。

设计依据是 69 个开源 harness 项目的源码调研，完整结论在 `IMPLEMENTATION.md`。

## 语言边界（硬约束）

只用两种语言：

- **Rust**：核心（日志、循环、守卫、上下文、记忆、持久化、编排）
- **Go**：插件层

两者之间只通过**进程边界 + JSON-RPC over stdio** 通信。不要引入 FFI / CGO / WASM。

不要引入第三种语言。前端的 HTML/CSS/JS 属于 Tauri 范畴，不计入，但当前阶段不做。

## 构建与测试

```bash
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

cargo build            # 编译
cargo test             # 全部测试
cargo fmt              # 格式化
cargo clippy --all-targets   # 静态检查
cargo run -p harness-cli -- selftest   # 守卫行为自检

cd plugins && go vet ./... && go build ./...
```

改动后必须跑 `cargo test` 和 `cargo run -p harness-cli -- selftest`，两者都过才算完成。

## 自举更新（硬约束）

在 hiq 仓库里修 hiq 自身的 bug 时，**源码验证通过不等于完成**：

- 只要改到了桌面版、`harnessd`、`orbit-pi`、插件、脚本或运行资源，
  必须在同一轮任务里执行 `bash scripts/self-update.sh`。
- 这个脚本是唯一允许的安装路径：它先跑内核测试、构建、打包、真引擎 smoke，
  全部通过后才原子替换 `~/Applications/hiq.app` 并重启。
- 不允许只改源码后让用户手工重新打包，也不允许绕过 smoke 直接覆盖 `.app`。
- 如果 self-update 失败，保留正在运行的旧版，修到通过为止；禁止把失败说成已更新。

这条规则让用户只需要在 hiq 里说“修这个问题”，agent 修完后会自动把修复装回
正在使用的桌面版。

## 代码约定

**注释写「为什么」不写「是什么」。** 尤其是：

- 阈值数字的来源（哪个项目、什么场景调的）
- 反直觉的设计（比如「为什么这里要重置」）
- 踩过的坑

**不要写防御性代码。** 项目内不出现 `unwrap_or_default()` 吞错误、`if x.is_some()` 加 `unwrap()` 这类模式。错误往上抛，由调用方决定。

**错误类型**：库层用 `thiserror` 定义明确错误，应用层用 `anyhow`。

## 七个机制的核心纪律

改任何一层前先读这条：

| 层 | 不可违反的纪律 | 来源 |
|---|---|---|
| L0 日志 | 消息是日志的**纯函数**；不要每条 fsync（用组提交）；uncertain 必须阻塞 | kiso `durability.md` / pi `group-commit.md` |
| L1 循环 | 不设硬上限；末轮禁工具但**保留工具定义**（保前缀缓存） | Codewhale `turn_budget.rs` / opencode `llm.ts:279` |
| L2 守卫 | 只对**相同的失败**熔断；成功即重置；指纹必须含 `blocks` | maka `tool-runtime.ts:369` / Raven `no_progress.py` / 天枢 `exploration-stall.ts:36` |
| L3 压缩 | 压缩只改投影不改日志；缓存快到期才动手；**miss 必须可归因** | maka 投影文档 / opencode `compaction.ts` / Codewhale `CACHE.md` |
| L3 降级 | 工具结果三段式：Full → Summary → DiskRef | Deva 实测（`~/.deva/data/chats/*.json`） |
| L4 记忆 | 存项目内不存家目录；记忆内容不可改只能新版本；配额只降不升 | ownmem `memory-audit.mjs` / Codewhale `auth.rs` |
| L5 持久 | 记忆失效则**拒绝交出 state**；恢复状态不恢复权限 | Codewhale `protocol.rs:278` |
| L6 编排 | 节点就绪要求所有上游 `succeeded`；运行前冻结工作流快照 | LoopForge `workflow_graph.go` |
| L7 扩展 | 项目扩展**不能**覆盖内建；坏了启动即失败；策略链单调 | kiso `extensions.md` |

## 测试要求

**守卫必须有反向用例。** 每个守卫至少三种测试：

1. 应该拦的（A-A-A 循环）
2. **不该拦的**（轮询、迭代-重试、长等待）
3. 边界（第 N 次恰好触发）

第 2 类最重要，也最容易漏。守卫写错的代价是杀掉合法长任务。

**历史 bug 要留回归测试。** 例如 `spiral_default_has_valid_window` —— 曾经用 `derive(Default)` 导致守卫永远不触发。

## 提交约定

提交信息用中文，格式：

```
<type>: <一句话概括>

<为什么这么改>
```

type 用 `feat` / `fix` / `refactor` / `docs` / `test`。

## 不要做的事

明确排除，防止范围失控：

- 多智能体协作（先把单 agent 做对；子智能体用同一循环 + 缩小权限）
- Web UI / 移动端（桌面是终态）
- 向量数据库（SQLite FTS5 + 可选 embedding 够用）
- 自研模型适配层（用 OpenAI 兼容协议）
- 插件市场（先有机制再说分发）
- 跨机器编排（单机做透再扩展）

## 当前进度

M1 完成：L0 + L1 + L2 + Go 插件协议。

下一步按 `IMPLEMENTATION.md` 第 3 节：

1. L3 上下文（token 校准 + 三段式降级 + 压缩触发）
2. L4 记忆
3. L5 持久化
4. L6 编排
5. L7 扩展宿主

**扩展放最后。** 前五个机制形状稳定后钩子面自然清楚，反过来会全部返工。
