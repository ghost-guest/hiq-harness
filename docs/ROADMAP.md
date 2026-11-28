# 项目收口路线图（V1 → V1.5）

> 2026-11-21 定稿。目标不是"修一个 bug"，是把 hiq-harness 做成一个
> **能装、能开、能自测、七层机制在桌面主路径真实生效**的完整产品。
> 本文是排期与验收口径的唯一来源；`docs/HANDOFF.md` 保留历史事实。

---

## 0. 决策记录（已生效）

| # | 决策 | 理由 |
|---|---|---|
| ADR-001 | **UI 主线是 `apps/orbit`**，以 orbit 为根基二开 | 已投入约 3 万行适配；GPUI 原生、无 webview，符合语言约束 |
| ADR-002 | `crates/desktop` **冻结**，不再投入；是否保留/删除留到 V1.5 后单独决策 | 与 orbit 重复造第二个桌面，违反"不自发明"；当前只服务 README 里的旧叙事 |
| ADR-003 | **多会话必须并发独立**，不是"回合中禁止切换" | owner 明确要求：两个会话切换应互不影响。拦截只是止损，不是产品 |
| ADR-004 | 文档只留一条真相：`HANDOFF.md`（历史/证据）+ `ROADMAP.md`（计划/验收） | `MULTI-DEVICE.md`、`DESKTOP.md`、`orbit-harness.md` 已有过期结论，必须收口 |

ADR-002 的落地方式：README 不再把纯 Rust 桌面写成当前能力；代码先不删，
避免误伤，等 V1 验收后再决定。

---

## 1. "完整"的可检验定义

满足以下 6 条才算 V1 完成，缺一条就是没完成：

1. **一条命令启动**：干净状态 `bash scripts/run-hiq.sh` 能起引擎 + harnessd + 界面，
   不需要手工拼 5 个环境变量。
2. **一条命令自测**：`bash scripts/smoke-app.sh` 从空会话开始，真引擎、真界面、
   真发一条消息，断言流式文本、工具调用、回合闭合、会话落盘、重启可恢复。
3. **多会话互不影响**：A 跑长任务时切到 B，B 能正常发消息；切回 A 能看到完整过程与结果；
   两侧事件、日志、守卫计数、模型/档位互不串。
4. **界面不撒谎**：每个可见控件要么真生效，要么明确显示"本版本不支持"；
   不允许点了转圈、静默失败、或显示一个后端根本没执行的权限档位。
5. **七层在主路径真实生效**：L0 日志、L1 循环、L2 守卫、L3 上下文、L4 记忆、
   L5 持久化、L6 编排、L7 扩展，每层都有一条"桌面 app 里真的跑到"的证据，
   不能只有 CLI 或单测证据。
6. **可安装**：`.app`/DMG 可启动，首次运行能配置 provider，数据目录不污染家目录，
   不自更新成别的产品（`orbit-harness.md` 已记录该事故）。

---

## 2. 当前基线（2026-11-21 实测）

> **2026-11-21 23:4x 更新（最新）**：桌面安装版已重新打包并替换；
> `harnessd` 134 tests 全绿；SSE 跨引擎重启真探针 PASS；`self-update.sh`
> 真引擎 smoke PASS（含 `/goal` 自动续跑与 `GOAL_COMPLETE`）；UA `hiq/0.1.0`。
> 多会话、权限三档、L3–L7 桌面入口
> 已接进主路径，证据见 `HANDOFF.md` 最新一节和 `UI-CAPABILITY-MATRIX.md`。
> 仍未自动化的是 TCC 授权后的物理键盘输入/目标 chip 截图。

| 项 | 结果 | 说明 |
|---|---|---|
| `cargo test --workspace` | **全绿** | 新增 `hiq-proxy` 8 条；交接文档的 419 已过期 |
| `cargo test -p orbit-pi` | **1935 passed / 1 failed** | 唯一红是已知设计差异 `session_park_cancels_custom_ui_with_a_top_level_flag` |
| `bash scripts/smoke-app.sh` | **PASS** | 真引擎全链路 + 多会话切换 + 侧栏扫描 2 条 + UA `hiq/0.1.0` |
| `dist/hiq.app`（debug） | **PASS** | 打包产物用同一 smoke 自测通过（`ORBIT_BIN=.../orbit-pi SKIP_BUILD=1`） |
| `xtask lint` | 4 条事故规则通过 | `ok lint：4 条事故规则全部满足` |
| `scripts/check-engine.sh` | 通过 | 无 crate 依赖引擎，无越界 path 依赖 |
| `bash scripts/gate.sh` | 通过 | 基线是**历史 JSON**，这一轮没有重跑跑分 |
| `acceptance.sh`（FAST） | **12 PASS / 15 SKIP** | 真引擎项全部 SKIP，不能算成立 |
| 真引擎验收 / 界面探针 / 打包启动 | **未验证** | 缺少 `HARNESS_ENGINE_BIN` / `CODEWHALE_HOME`；锁屏时 UI 探针也会 SKIP |

---

## 3. 缺口清单（按严重度）

### P0：产品语义错误

**3.1 多会话互相踩踏（已实测）**

- 现象：会话 A 回合中切到 B，再切回 A，A 的回合永不闭合；后续发消息没有回执。
- 证据：`scripts/probe-switch-midturn.sh` 实测"本轮共闭合 0 个回合"；
  `docs/KERNEL-STATUS.md` §"第 5 格"。
- 根因：`harnessd` 只有一个当前线程 + 一个 SSE 订阅（`http_engine.rs::ensure_stream`），
  `SwitchSession` 会把订阅换到 B；A 的引擎回合还在跑，但没人再收它的事件。
- 为什么"加个 turn_active 拦截"被回退：那是第二份真相，和日志不同步；
  正确判据只有 `log.project().turn_open` 的保守近似 + `turn.completed` 校正。

**3.2 权限档位是假的（高）**

- 界面有 Supervised / AutoAcceptEdits / FullAccess 三档（`orbit-pi/src/access.rs`），
  但真正执行它的是 pi 的 `contrib/orbit-guard-extension`（JS）。
- harness 模式下 `run-hiq.sh` 固定 `auto_approve:true`。这个开关会**关掉整条守卫/审批/插件路径**
  （`docs/KERNEL-STATUS.md` §"守卫跨回合"已写明）。
- 结果：用户选 Supervised，后端仍然全部放行。这是安全语义错误，不是 UI 小问题。

**3.3 七层只在 CLI 生效，桌面主路径缺层**

- `harnessd` 只依赖引擎 + 自己的 L0/L2 桥；**没有引用** `harness-memory` /
  `harness-persist` / `harness-orchestrate` / `harness-context`。
- 因此 README 里"记忆召回、收据/检查点、SOP、三段式降级"这些在桌面 app 里没有入口，
  只有 `harness run` / `harness sop` 有。
- 需要逐层决定：迁进 harnessd 主路径，还是明确标注"仅 CLI"。
  按 owner 的"完整"要求，默认应迁进主路径。

### P1：界面与能力面

**3.4 pi 扩展整体空转**

- orbit 的六个 bundled extension（quota / guard / auto-title / workflow / subagents / suggestions）
  都是 JS，通过 `--extension` 交给 pi；harnessd 不认这个参数。
- 界面上对应的能力（自动标题、Plan/Build/Ask、子代理、配额桥）现在要么不工作，
  要么显示默认值。
- 处理原则：能迁的迁（workflow → harness 守卫；auto-title → 首条消息标题或模型生成），
  不能迁的**明确禁用**（子代理与 root AGENTS "不做多智能体协作"冲突，必须隐藏入口）。

**3.5 能力面未盘点**

- `GetCommands` 在引擎没有 capability 端点时返回空列表（`mapping.rs:258-261`），
  斜杠命令面板可能是空的。
- `Compact` 现在是 `na("manual compaction", ...)`（`mapping.rs:312`），
  但界面有手动压缩入口；点了只会得到一句不可用。
- `CloneSession` 是本地空回复（`mapping.rs:217-219`），`Raw` 直接拒绝。
- 需要一张 `docs/UI-CAPABILITY-MATRIX.md`：每个可见控件 → 命令 → 后端路径 → 判定。

**3.6 应用级自测缺失**

- 现有 `probe-ui.sh` 只验证"控件画出来了"，没有验证"发一条消息 → 流式 → 工具 → 收尾"。
- macOS 拦截第三方 keystroke / AX 注入，不能靠键盘自动化；需要 app 内建的 selftest 钩子。

### P2：工程与收尾

- CLI 普通 HTTP 仍是手写解析（`crates/cli/src/server.rs`）；需 axum/tokio-tungstenite
  或双端口，是一次 async 重构。**不在 orbit 主路径上，V1 不排期**，V1.5 再定。
- `apps/orbit` 的 `session_park_cancels_custom_ui_with_a_top_level_flag` 是已知设计差异；
  要么补 extension-UI 子协议，要么正式声明不支持并隐藏相关入口。
- `zh-CN.yml` 仍有约 158 处 `pi` 字样；品牌收口放最后。
- `MULTI-DEVICE.md` 描述的是 Next.js + assistant-ui，仓库里没有 `apps/ui`；
  与"只 Rust + Go"也冲突。V1 不实现手机端，文档归档。

---

## 4. 多会话：目标语义与实现路线

### 4.1 owner 要的语义（按 tab 理解）

| 场景 | 期望 |
|---|---|
| A 回合中切到 B | A 继续跑；B 可以立刻发新消息；A 的事件不进 B 的对话 |
| 切回 A | 看到 A 的完整过程（含切走期间的流式增量）与最终结果 |
| A 回合中点 Abort | 只停 A，不影响 B |
| A 回合中 Steer/FollowUp | 只进 A 的回合队列 |
| 模型/档位 | 每会话各自保存，互不覆盖 |
| 一个会话的 harnessd 崩溃 | 其他会话继续可用；崩溃的会话有明确错误与恢复入口 |
| 退出 app 时仍有回合在跑 | 明确提示；选择等待完成或中断，不能静默丢 |

### 4.2 推荐实现：一会话一 harnessd 子进程（session pool）

理由：

- 引擎的 SSE 本来就是 **per-thread**（`GET /v1/threads/{id}/events`），
  多个 harnessd 各自订阅自己的线程，不需要改引擎。
- `PiClient` 上游本来就是"每条会话一个运行时进程"的形状
  （`orbit-rpc/src/client.rs` 文件头注释），我们现在把它收回成单进程，
  反而丢掉了隔离。恢复成 pool 是回到成熟形状，不是自发明。
- harnessd 的 Supervisor 目前是单会话结构（`server.rs:20-37`：`state`、
  `text_buffer`、`reasoning_buffer`、`tool_seen`、`guards` 都是全局单份）。
  改成单进程多会话要大改所有这些状态；进程池则天然隔离，改动集中在 orbit-rpc/orbit-pi。
- 崩溃隔离：一个会话的 bug 不带走整个 app。

改动点：

1. `orbit-rpc` 增加 `SessionPool`：`session_id → PiClient`；每个 client 有自己的
   命令队列、事件接收器、stderr 环、退出状态。
2. `orbit-pi` 的 `adopt_client` 改为"选中 pool 里的 client"，不再 drop 旧 client；
   后台 client 的事件进入**有界缓冲**（例如每会话 10k 条，溢出记一条截断告警）。
   切回时先回放缓冲，再接实时流。
3. 每个 client 用**独立状态目录**：`<workspace>/.harness/sessions/<session_key>/`，
   至少 `timebus.ndjson` 必须分文件——现在所有进程共用一份 log 会打乱 seq。
4. 事件路由：`orbit-pi` 的 UI 事件处理保持单入口，但入队时带 `session_key`；
   只有 active 会话的事件进入当前 transcript，后台事件只更新该会话的状态快照。
5. 并发上限：默认 2 个同时跑的回合（`HARNESS_MAX_CONCURRENT_TURNS`），
   超出的进每会话队列，界面显示"排队中"。
6. 退出/重启：app 退出时逐个 drop；重启后按会话文件 reattach，
   运行中但未闭合的回合要么 resume 后查 `GetEntries` 校正，要么明确标"已中断"。

**先做 spike（0.5 天，硬门槛）**：起两个线程、两个 SSE 订阅、同时 `turn/start`，
证明引擎真的能并发跑两回合。若引擎串行化，产品语义改成"后台队列串行执行"，
但隔离与事件不串仍然必须成立；这个结论写进验收，不猜。

### 4.3 备选方案（不推荐，记录在此）

单 harnessd 进程内多会话：把 `Supervisor` 拆成 `SessionRuntime` map，
事件加 `threadId` 后由 orbit 路由。优点是插件/记忆/模型路由只有一份；
缺点是动 7k 行内核的全部单会话状态，且一个 panic 带走所有会话。
只有在"插件必须跨会话共享状态"成为硬需求时才升级到这个方案。

---

## 5. 应用级自测（smoke-app）

### 5.1 为什么不能靠键盘自动化

macOS 会拦第三方 keystroke 与 AX 注入（`docs/orbit-harness.md` 已记录，
需要辅助功能授权，弹框会阻塞脚本）。所以"在输入框打字"不能作为 CI 验收。

### 5.2 做法：app 内建 selftest 钩子

- 新增环境变量 `HIQ_SELFTEST=1` 与 `HIQ_SELFTEST_OUT=/tmp/....json`。
- 钩子只在显式环境变量下启用；使用独立临时会话/状态目录，绝不碰用户现有会话。
- 窗口就绪后，走**真实 client 路径**（同一个 `PiClient` / 同一套事件处理）：
  建会话 → 发固定 prompt（例如"只回复 SELFTEST-OK，并列出当前目录"）→
  等 `turn.completed`（超时 120s）→ 写 JSON：
  `{ok, text, tool_calls, turn_closed, session_path, engine, harnessd}`。
- 这验证的是除物理键盘外的整条链路：RPC、流式、工具、收尾、落盘。
  "键盘输入"单独标注为未自动化，不假装覆盖。

### 5.3 `scripts/smoke-app.sh` 的步骤

1. 前置检查：`HARNESS_ENGINE_BIN`、`CODEWHALE_HOME`、Rust/Go 工具链；
   缺任何一项**直接红**（release 模式不接受 SKIP）。
2. 构建 `harnessd` + `orbit-pi`；用临时 `HIQ_STATE` / `HARNESS_SESSIONS_DIR`。
3. 起引擎（随机端口）→ 起 app（selftest 钩子）。
4. 等 JSON 结果；断言文本含 `SELFTEST-OK`、至少 1 个工具调用、回合闭合。
5. 截图 + `xtask ocr`：断言侧栏、输入区、模型名、回复标记都在。
6. 杀掉 app，重启一次；断言会话仍在侧栏、历史可读回。
7. 多会话场景：A 发长任务 → 切 B → B 发消息 → 切回 A；两边都闭合。
8. 清理：断言没有残留 `orbit-pi` / `harnessd` / 引擎进程，退出码为 0。

### 5.4 打包形态

- `--packaged` 模式直接跑 `.app/Contents/MacOS/orbit-pi`，验证 bundle 内路径、
  资源、签名后仍能启动并 selftest。
- 再用 `open` 启动一次，只断言进程存活 + OCR 关键控件（`open` 不继承环境变量，
  所以配置走 `~/.hiq/config.json`，这也是首启配置的雏形）。

---

## 6. 里程碑与验收

工期按"一个熟练工程师、已有代码基础"估，单位人日。

| 里程碑 | 内容 | 验收（必须现场跑） | 工期 |
|---|---|---|---|
| **M0 基线与契约** | ADR 落地；`UI-CAPABILITY-MATRIX` 骨架；`release-check.sh`；文档归档 | 真引擎 `acceptance.sh` **27/27**；`release-check` 在缺引擎时红 | 1 |
| **M1 应用自测骨架** | `smoke-app.sh` + app selftest 钩子 + OCR 断言 | 一条命令从空状态跑通单会话全链路 | 2 |
| **M2 多会话隔离** | spike → session pool → 后台缓冲 → 侧栏状态 → 并发上限 | A/B 并发探针 + UI 自测；崩溃隔离；重启恢复 | 5 |
| **M3 权限模型** | 三档映射到 thread body/守卫；审批卡；`AnswerApproval`；超时默认拒绝 | 3 档 × 读/写/命令矩阵；拒绝不卡死；守卫真生效 | 3 |
| **M4a 上下文** | 预算校准接真实 usage；自动压缩触发；工具结果三段式降级 | 长会话压缩前后缓存命中与日志可归因 | 2 |
| **M4b 记忆** | 项目记忆召回/写回进主路径；面板可查 | 关掉 app 再开，能召回上一轮决策 | 3 |
| **M4c 持久化** | 收据/检查点进主路径；uncertain 阻塞；恢复入口 | 杀进程重启后未决副作用被拦、可裁决 | 2 |
| **M4d 编排** | SOP 在界面有入口（复用 orbit 组件）或正式降级为 CLI-only | 一个真实 SOP 在 app 里跑完，节点状态可见 | 3 |
| **M4e 扩展** | Go 插件在 app 里加载；deny 可见；崩溃隔离 | 插件 deny 一条命令，回合继续且有记录 | 2 |
| **M5 稳定性** | 引擎崩溃重启、SSE 断线、睡眠唤醒、长任务、取消/超时 | 故障矩阵全绿；任何情况无"永久转圈" | 3 |
| **M6 打包首启** | `.app`/DMG、名称图标、首启配置、数据目录、禁用自更新 | 干净 HOME 安装 → 配置 → 首条消息成功 | 2 |
| **M7 收口** | 文档单一真相、README 对齐、桌面版去留决策 | 新人按 README 能跑通；无过期文档 | 1 |

**总计约 27 人日（不含 M4d 的额外调研）。**
建议顺序：M0 → M1 → M2 → M3 → M5 → M6 先形成 V1 可用产品（约 16 人日），
M4 各层随后补齐为 V1.5；M4 的每一小项独立验收，不阻塞 V1 发布。

---

## 7. 明确不做（防止范围失控）

沿用 root `AGENTS.md` 与 HANDOFF 的排除项：

- 不做多智能体协作；orbit 的 subagent 入口必须隐藏/禁用并说明原因。
- 不做 Web UI / 手机端 / 跨机器编排；`MULTI-DEVICE.md` 归档。
- 不做向量数据库、插件市场、自研模型适配层。
- 不引入第三种语言；orbit 的 JS 扩展不再作为运行时依赖。
- 不为了"统一"去重写 orbit 界面；只在适配层与必要的状态管理上改。

---

## 8. 风险与待 owner 拍板

| 风险 | 影响 | 处理 |
|---|---|---|
| 引擎是否真能并发跑两个回合 | 决定 M2 语义 | spike 先验；若串行则后台排队，但隔离仍成立 |
| provider 并发/限流 | 两个会话同时跑可能互相拖慢 | 默认并发 2，可配置；界面显示排队 |
| 审批卡增加操作摩擦 | owner 可能更想要全放行 | 默认档位待定：建议 Supervised，可一键切 FullAccess |
| M4 迁层改动大 | 可能影响已稳定的引擎路径 | 每层独立开关 + 独立验收，随时可回退 |
| 打包签名/公证 | 别的 Mac 上 Gatekeeper 警告 | V1 先 ad-hoc 签名并如实说明 |

需要 owner 给的三件事：

1. `HARNESS_ENGINE_BIN` 与 `CODEWHALE_HOME` 的固定路径（真引擎验收与 smoke 都需要）。
2. 默认权限档位选 Supervised 还是 FullAccess。
3. M4 的七层是"V1 必须全上"，还是接受"V1 先产品闭环、V1.5 补层"。
