# HIQ 六项能力开源调研矩阵

> 2026-11-27。调研口径：GitHub 仓库元数据快照 `/tmp/hiq-repos.jsonl`
> （74 个项目，含 stars / language / license / archived），加本地源码核对。
> star 只用于判断社区规模，不作为技术选票；最终选择必须能落到 HIQ 的
> **Rust + Go、无 FFI/CGO/WASM、进程边界**约束。

## 结论先行

| 能力 | 采用的主方案 | 直接迁移的源码/协议 | 明确不采用 |
|---|---|---|---|
| Rust/Go 插件 | Dima PluginManager 记账 + Rust/Go sidecar 以 MCP stdio 暴露工具 | Dima `plugin_manager.rs`、`record.rs`；MCP Go/Rust SDK 的 stdio 生命周期 | Pi npm/JS 扩展、Extism/WASM、把 `go-plugin` 全家桶塞进主通道 |
| 浏览器 + Computer Use | `agent-desktop` 做桌面 AX；`chromiumoxide` 做纯 Rust CDP | `agent-desktop` 的 snapshot/ref/stale-ref 语义；CDP 的 Page/Runtime/Input 域 | Playwright MCP / chrome-devtools-mcp 作为生产运行时（Node） |
| 手机互联 | Rust WebSocket 网关 + QR 配对 + 设备 token hash + PWA | `ccpocket` 的配对、鉴权、断线恢复、delta 推送模型 | RustDesk 全量远控、scrcpy 镜像、依赖公网中继才能用 |
| 记忆 | Deva 三层作用域 + 标题索引/按需读取 + 现有 `crates/memory` 纪律 | Deva `memory.ts` 的 60/1500/4000/60/3000/1500 常量与工具协议 | Mem0/Letta/Zep 的 Python/TS 服务作为生产依赖 |
| 角色 | Deva persona + Roo Code 的工具组/文件正则/`whenToUse` | Deva `personas.ts`；Roo Code `CustomModesManager.ts` | CrewAI/MetaGPT 式“多智能体剧本”当角色系统 |
| 外部 Agent | ACP 优先，CLI 适配器兜底 | ACP v1 schema 的 `initialize/session/new/session/prompt/session/update/request_permission/cancel` | 为每个 Agent 私写一套不可复用的 RPC |

## 0. 共同约束

1. 只允许 Rust + Go。前端只作为 Rust 服务端承载的静态 PWA，不引入第三语言服务。
2. 不引入 FFI / CGO / WASM。能执行二进制的第三方能力走 **子进程 + stdio/socket**。
3. 不自研协议。优先采用已经有 schema、版本协商和真实客户端实现的协议。
4. 所有能力都必须经过 HIQ 的审批与权限边界，不能因为“是插件/外部 Agent”就绕过。

---

## 1. Rust / Go 插件

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `arcships/dim` | 663 | Rust | MIT | `plugin.*` RPC、`dim-plugin.json`、code/skills/MCP/hooks/UI 五类内容 | **采用记账与生命周期** |
| `hashicorp/go-plugin` | 6134 | Go | MPL-2.0 | 独立进程 + RPC + 握手 + 版本化插件 | 参考崩溃隔离；不作为 HIQ 主协议 |
| `modelcontextprotocol/go-sdk` | 5397 | Go | GitHub API: NOASSERTION | MCP server/client、stdio/HTTP | **Go sidecar 主通道**，许可证引入前复核 |
| `modelcontextprotocol/rust-sdk` | 4148 | Rust | GitHub API: NOASSERTION | MCP server/client、stdio/HTTP | **Rust sidecar 主通道**，许可证引入前复核 |
| `modelcontextprotocol/servers` | 92283 | TS | NOASSERTION | 参考 MCP 工具服务器集合 | 只参考工具契约，不引入 Node 运行时 |
| `openai/codex` | 136584 | Rust | Apache-2.0 | 工具注册、审批、MCP 客户端、插件式能力面 | 参考工具生命周期与审批边界 |
| `aaif-goose/goose` | 57041 | Rust | Apache-2.0 | extension + MCP + recipes | 参考 Rust 扩展装载，不照搬其运行时 |
| `anomalyco/opencode` | 229411 | TS | MIT | plugin hooks、工具前后拦截 | 参考 hook 事件面，不引入 TS |
| `earendil-works/pi` | 124074 | TS | MIT | npm 包/本地扩展、RPC 扩展 | **否决为主路径**：违反 Rust/Go 约束 |
| `extism/extism` | 5845 | Rust | BSD-3-Clause | WASM 插件沙箱 | **禁止**：项目硬约束不允许 WASM |
| `pulumi/pulumi` | 25945 | Go | Apache-2.0 | 多语言 provider 进程协议、schema | 参考“宿主与 provider 分进程”的版本化契约 |
| `hashicorp/terraform-plugin-go` | 157 | Go | MPL-2.0 | Go 插件协议绑定 | 参考类型化握手，不引入 Terraform 生态 |
| `activepieces/activepieces` | 25748 | TS | NOASSERTION | 400+ MCP/自动化连接器 | 只参考连接器目录，不作为运行时 |

### 选择理由（辩证）

**选 Dima PluginManager 做“安装记录 + 启停 + 更新 + 拒绝原因”，不选
`go-plugin` 做主通道。**

- Dima 已经是 HIQ 的权威内核，`plugin.list/install/enable/disable/reload/
  update/remove` 已存在，且 `dim-plugin.json` 已经能声明 MCP、hooks、skills、
  UI 四类内容。再接一套 `go-plugin` 会形成两份安装真相。
- `go-plugin` 的优点是成熟握手、版本协商、进程崩溃隔离；缺点是每类插件都要
  自带 RPC 家族，工具 schema 不可发现，模型无法直接调用。MCP 已经解决了
  “工具可发现 + stdio 生命周期”，所以 `go-plugin` 只借鉴隔离，不做主协议。
- 插件语言边界：官方插件只接受两种交付物：
  1. **Rust 二进制**，以 MCP stdio 暴露工具；
  2. **Go 二进制**，以 MCP stdio 暴露工具。
  Dima 只负责记录安装目录、启停和把 `mcp.json` 注册给会话，不执行 JS/Python
  代码插件。
- 为什么不用 Extism：项目硬约束明确禁止 WASM；即使它沙箱更好，也不能作为
  HIQ 的官方路径。
- 为什么不用 Pi 包管理：npm/JS 扩展无法满足“官方插件必须 Rust 或 Go”，
  且 Pi 的 `settings.json` 不是 Dima 的权威状态。

### 迁移边界

- 复用：Dima `plugin.*` RPC、`dim-plugin.json` 的 `mcp` 字段、MCP stdio 生命周期。
- 新增：HIQ 插件清单约束 `runtime: "rust" | "go"`、`entry`、`tools`、`permissions`。
- 不迁移：Dima 的 Python 入口 `py:<module>`、Node runtime、npm 依赖安装。
- 代码来源注释必须写：`基于 arcships/dim crates/dim-app-server/src/plugin_manager.rs`。

---

## 2. 浏览器控制 + Computer Use

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `vercel-labs/agent-desktop` | 26886 | Rust | Apache-2.0 | OS accessibility tree、JSON snapshot、ref 操作、MCP stdio | **采用为桌面 AX 层** |
| `trycua/cua` | 33007 | Rust | MIT | 跨 OS 沙箱、computer-use 驱动、benchmark | 参考沙箱与跨平台抽象，不整体嵌入 |
| `browser-use/browser-use` | 122155 | Python | MIT | 浏览器 Agent + DOM 抽取 | 参考观察/动作循环，不引入 Python |
| `ChromeDevTools/chrome-devtools-mcp` | 59502 | TS | Apache-2.0 | CDP 之上的 MCP 工具 | 参考工具面，不引入 Node |
| `microsoft/playwright-mcp` | 40183 | TS | Apache-2.0 | Playwright 语义 + accessibility snapshot | 参考网页语义，不作为生产运行时 |
| `browserbase/stagehand` | 26160 | TS | MIT | 自然语言网页动作 | 参考“动作抽象”，不引入 TS |
| `Skyvern-AI/skyvern` | 23552 | Python | AGPL-3.0 | 视觉 + DOM 工作流 | **否决**：AGPL + Python 运行时 |
| `web-infra-dev/midscene` | 15785 | TS | MIT | 自然语言 E2E、视觉定位 | 参考验收脚本表达，不嵌入 |
| `OpenAdaptAI/OpenAdapt` | 1902 | Python | MIT | 录制/重放/自愈 GUI 工作流 | 参考失败恢复，不嵌入 |
| `OpenAI/openai-cua-sample-app` | 1936 | TS | MIT | CUA 多环境示例 | 参考动作空间 |
| `microsoft/OmniParser` | 25649 | Python | CC-BY-4.0 | 纯视觉屏幕解析 | **否决为主路径**：截图/像素成本高，且许可证不适合直接改 |
| `bytedance/UI-TARS-desktop` | 39594 | TS | Apache-2.0 | 多模态 GUI Agent | archived；只参考交互 |
| `mattsse/chromiumoxide` | 1445 | Rust | Apache-2.0/MIT | 纯 Rust async CDP，launch/connect Chrome | **采用为浏览器层** |

### 选择理由（辩证）

**桌面选 `agent-desktop`，浏览器选 `chromiumoxide`。**

- `agent-desktop` 的 README 明确说明：不截图、不做像素匹配，直接读 macOS AX /
  Windows UIA / Linux AT-SPI；动作后用新 snapshot 验证。它原生 Rust、Apache-2.0，
  且提供 `agent-desktop mcp`，正好落在“子进程 + MCP stdio”约束内。
- 它的 `STALE_REF` / `AMBIGUOUS_TARGET` 是 HIQ 最需要的安全语义：UI 变了就
  必须重新观察，不允许拿旧引用盲点。这比自研“屏幕坐标点击”可靠一个数量级。
- 它是 headless 默认，`--headed` 才物理输入；HIQ 默认 headless，审批后可按需
  放开。macOS 需要 Accessibility 授权，必须做首次引导，不能静默失败。
- 浏览器不能交给 `agent-desktop`：它的 FAQ 明确不自动化网页。因此网页走 CDP。
- `chromiumoxide` 是纯 Rust async CDP，可直接 launch/connect Chrome；不需要
  Node/Playwright。Playwright MCP 和 chrome-devtools-mcp 只作为“工具命名与
  观察粒度”的参考，不作为生产依赖。
- 为什么不用 `browser-use` / `Skyvern` / `OmniParser`：它们是 Python 进程，
  违反语言边界；视觉方案还会把上下文成本推高，和 HIQ 的缓存纪律冲突。
- 为什么不用截图式 CUA：截图需要视觉模型、分辨率/缩放/暗色主题都会漂移，
  失败不可归因；AX 树是结构化证据，适合审计。

### 迁移边界

- 复用：`agent-desktop` 的 snapshot/ref/error code/CLI/MCP 形态；
  `chromiumoxide` 的 CDP 连接与 Page/Runtime/Input 域。
- 新增：HIQ 审批包装、权限缺失引导、动作审计日志、截图仅在诊断时按需生成。
- 不迁移：agent-desktop 的 C ABI（FFI 禁止）；只走 CLI/MCP 子进程。
- 来源注释：`基于 vercel-labs/agent-desktop README + crates/*`；
  `基于 mattsse/chromiumoxide src/*`。

---

## 3. 手机控制 HIQ

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `K9i-0/ccpocket` | 1113 | Dart + TS | MIT | Bridge、QR 配对、WebSocket、token、断线恢复、推送 | **采用协议模型** |
| `anywhere-labs/Agents-Anywhere` | 3794 | TS | Apache-2.0 | connector、pairing、session inventory、runtime capabilities | 参考状态机与能力协商 |
| `omnara-ai/omnara` | 3456 | Go | Apache-2.0 | 自托管 Agent 平台、移动端控制 | 参考 Go 服务端组织，不整体引入 |
| `slopus/happy` | 24852 | Swift | MIT | 多 Agent 移动端编排 | 参考移动交互，不引入 Swift 服务端 |
| `rustdesk/rustdesk` | 131666 | Rust | AGPL-3.0 | 全量远程桌面 | **否决**：远控桌面不是 Agent 控制，AGPL 风险 |
| `localsend/localsend` | 101050 | Dart | Apache-2.0 | 局域网发现与传输 | 参考发现，不承担会话控制 |
| `Genymobile/scrcpy` | 155840 | C | Apache-2.0 | Android 屏幕镜像/输入 | **否决**：镜像不是 HIQ 会话协议 |
| `KDE/kdeconnect-kde` | 4198 | C++ | NOASSERTION | 设备配对、通知、文件 | 参考配对体验，不引入 C++ |
| `syncthing/syncthing` | 90883 | Go | MPL-2.0 | P2P 同步、设备 ID | 参考设备身份，不做文件同步主路径 |
| `tailscale/tailscale` | 39672 | Go | BSD-3-Clause | WireGuard 组网 | 外网连接的后置选项，不做基本前提 |
| `powerfooI/roamgate` | 328 | TS | MIT | 桌面/移动远程终端 | 参考响应式控制面 |
| `vibex-ai/vibex` | 328 | Rust | AGPL-3.0 | ACP 桌面/移动工作台 | 参考 ACP 复用，不整体引入 |
| `tuchg/Lucarne` | 345 | Rust | MIT | 0 侵入通知/审批/恢复 | 参考“只做审批与恢复”的最小面 |
| `BlackBeltTechnology/pi-agent-dashboard` | 354 | TS | MIT | mDNS/zrok 远程会话 | 参考局域网发现 |

### 选择理由（辩证）

**选 `ccpocket` 的安全模型，不选 RustDesk/scrcpy 的远控模型。**

- 用户要的是“手机控制 HIQ 会话”，不是“把桌面像素搬到手机”。远控会带来
  屏幕分辨率、键鼠映射、剪贴板、权限和延迟的全套问题，且无法结构化审批。
- `ccpocket` 的核心资产正是 HIQ 需要的：QR 配对、设备 token、默认生成
  `~/.ccpocket/bridge-api-key`（0600）、`/admin/*` 只接受 loopback + 每次启动
  pairing secret、`BRIDGE_ALLOWED_DIRS` 限制访问目录、断线后重发未完成消息、
  恢复流式更新。这些都可以在 Rust 网关中重写，不引入 Node。
- 传输先做局域网 `ws://<lan-ip>:<port>`，外网推荐 Tailscale；不把公网中继
  设为基本前提。这样首版可验证、可关闭、无云依赖。
- 手机端不用另写 Swift/Kotlin：由 Rust 服务端提供 static PWA，手机浏览器直接
  使用。PWA 只是 HTML/CSS/JS 资产，不计入服务端语言。
- 为什么不选 RustDesk：AGPL-3.0、全量桌面远控、与 Agent 会话协议不匹配。
- 为什么不选 scrcpy：需要 Android 调试桥和屏幕镜像，无法表达“审批/取消/看流”。
- 为什么不选 Syncthing/Tailscale 作为首版核心：它们是网络层，不是会话层；
  首版先把配对、鉴权、会话 API 做对，跨网再叠加。

### 迁移边界

- 复用：`ccpocket` 的 pairing/QR/token hash/loopback admin/断线恢复思路。
- 新增 Rust 网关：`hiq-gateway`，只暴露 session 方法与审批，不暴露管理面。
- 复用仓库 `crates/core/src/wire.rs` 的 Cindy 风格信封；不复用其 Node bridge。
- 安全底线：token 只存 hash、设备可 revoke/rotate、所有写操作进审批、默认只
  绑定局域网地址、管理 API 仅 loopback。

---

## 4. 长期记忆

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `sqfcyily/deva` | — | TS | MIT | global/role/project 三层、标题索引、按需 `memory_read` | **采用作用域与预算模型** |
| `mem0ai/mem0` | 69514 | Python | Apache-2.0 | 记忆抽取、更新、检索服务 | 参考抽取/去重，不引入 Python 服务 |
| `vectorize-io/hindsight` | 63702 | Python | MIT | 经验学习、记忆巩固 | 参考巩固流程，不引入服务 |
| `letta-ai/letta` | 25561 | — | Apache-2.0 | stateful agent、core/archival memory | 参考分层，否决重服务 |
| `getzep/zep` | 5021 | Python | Apache-2.0 | 时序知识图谱记忆 | 参考时间衰减，不引入图数据库 |
| `topoteretes/cognee` | 33654 | Python | Apache-2.0 | 记忆图谱 + 检索 | 参考图谱，不引入 Python |
| `volcengine/OpenViking` | 42874 | Python | AGPL-3.0 | 上下文数据库、记忆/RAG/skills | **否决**：AGPL + 重服务 |
| `TencentCloud/TencentDB-Agent-Memory` | 31213 | TS | NOASSERTION | 团队级 Chat/Skill/LLM-Wiki/Code-Graph | 参考资产分类，不引入 |
| `rohitg00/agentmemory` | 30610 | TS | Apache-2.0 | 编码 Agent 持久记忆 | 参考 benchmark 与工具面 |
| `gastownhall/beads` | 29130 | Go | MIT | 本地优先、SQLite、依赖图 | 参考本地存储与 issue 化记忆 |
| `MemTensor/MemOS` | 12520 | TS | Apache-2.0 | 自演化记忆 OS、混合检索 | 参考检索融合，不引入 TS |
| `basicmachines-co/basic-memory` | 4721 | Python | AGPL-3.0 | Markdown 知识库 | 否决：AGPL + Python |
| `doobidoo/mcp-memory-service` | 2157 | Python | Apache-2.0 | REST + 知识图谱 + 巩固 | 参考 API 形态，不引入 |

### 选择理由（辩证）

**选 Deva 的“索引在上下文、正文按需读”，不选 Mem0/Letta 的“把记忆服务化”。**

- Deva 的实现已经用真实预算约束住了上下文：标题最多 60 字、正文最多 1500 字；
  全局/角色索引 4000 字、项目索引 3000 字；全局/角色 100 条、项目 60 条。
  这些数字不是拍脑袋，是它已经在产品里运行的配额。
- 它只把标题索引随消息下发，正文由 `memory_read` 按 id 读取，天然避免“记忆越多
  越污染前缀缓存”。这和 HIQ 的 99.5% 缓存目标同向。
- 它把记忆分成 global / role / project 三层，正好对应 HIQ 的“用户习惯 / 角色
  知识 / 项目事实”，不会把临时项目信息写进全局。
- 为什么不直接嵌 Mem0/Letta：它们需要 Python/TS 服务或数据库，违反语言边界；
  且服务化后每次召回都变成额外网络/进程调用，难以归因缓存 miss。
- 为什么不选 OpenViking/Basic Memory：AGPL 许可证不适合直接二开进闭源桌面。
- 为什么保留现有 `crates/memory`：它已经有版本、封口、配额、RRF、睡眠整合；
  Deva 提供的是产品层作用域和索引协议，不是替换底层纪律。

### 迁移边界

- 复用：三层作用域、索引/正文分离、60/1500/4000/60/3000/1500 预算、
  `memory_read/write/delete` 工具名。
- 复用现有：内容不可改只能新版本、配额只降不升、项目内优先。
- 不迁移：Deva 的 IPC/Electron 主进程实现；改为 Rust 服务 + Dima session
  `appendSystemPrompt` 注入。

---

## 5. 角色

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `sqfcyily/deva` | — | TS | MIT | `personas/<id>.md`、frontmatter、稳定 id、按角色模型/工作区 | **采用 persona 主模型** |
| `RooCodeInc/Roo-Code` | 24237 | TS | Apache-2.0 | custom modes、slug、roleDefinition、groups、fileRegex、whenToUse | **采用能力边界语义** |
| `cline/cline` | 71928 | TS | Apache-2.0 | modes/rules/workflows | 参考规则叠加 |
| `Kilo-Org/kilocode` | 28140 | TS | MIT | 模式与工具权限 | 参考权限表达 |
| `crewAIInc/crewAI` | 61307 | Python | MIT | role/goal/backstory 多 Agent | **否决**：剧本式多 Agent，不是单会话角色 |
| `FoundationAgents/MetaGPT` | 71493 | Python | MIT | 角色分工 + SOP | 参考职责描述，不引入 |
| `OpenBMB/ChatDev` | 34888 | Python | Apache-2.0 | 多角色公司模拟 | 否决：与 HIQ 单 Agent 主线不符 |
| `microsoft/autogen` | 61972 | Python | CC-BY-4.0 | 多 Agent 编排 | archived；否决为主路径 |
| `langchain-ai/langgraph` | 45478 | Python | MIT | 图状态机编排 | 参考状态机，不引入 Python |
| `arcships/dim` | 663 | Rust | MIT | AgentProfile `{name, description, systemPrompt, tools, model}` | **采用为运行期注入边界** |
| `aaif-goose/goose` | 57041 | Rust | Apache-2.0 | recipes/extensions | 参考 recipe 组合 |
| `openai/codex` | 136584 | Rust | Apache-2.0 | AGENTS.md/权限/子代理 | 参考规则优先级 |
| `anomalyco/opencode` | 229411 | TS | MIT | agent config/mode | 参考配置形态 |
| `K9i-0/ccpocket` | 1113 | Dart | MIT | 角色/Agent 选择 UI | 参考移动端选择体验 |

### 选择理由（辩证）

**Deva persona 做“身份与提示词”，Roo Code 做“能力边界”。**

- Deva 已经把角色落成稳定文件：`~/.deva/personas/<id>.md`，frontmatter 有
  `name/description/avatar/model/workspace`，正文就是追加系统提示词；显示名可改，
  id 不搬文件；多个角色可同时启用，不是单选。这些语义正好适配 Dima 的
  `AgentProfile` 与 `session.create.appendSystemPrompt`。
- Deva 还处理了“删除角色要重分配任务/记忆”“角色默认工作区”这类产品问题，
  比只做 prompt 切换完整。
- 但 Deva 的角色没有细粒度工具边界。Roo Code 的 `groups`、`edit.fileRegex`、
  `whenToUse` 正好补上：角色可以收窄工具组，文件编辑可以限制路径，编排可以
  按 `whenToUse` 选角色。
- 为什么不用 CrewAI/MetaGPT/ChatDev：它们把角色当成多 Agent 剧班的成员，
  会自然滑向“多智能体协作”；HIQ 当前主线是单 Agent + 可切换角色，外部 Agent
  协同另立第六项，不能混在一起。
- 为什么不用 LangGraph：它是编排框架，不是角色文件格式；引入 Python 运行时
  违反语言边界。

### 迁移边界

- 复用：Deva persona 文件格式、稳定 id、模型/工作区、删除重分配；
  Roo Code 的工具组、文件正则、`whenToUse`、项目覆盖优先级。
- 运行期：角色 prompt 放 `appendSystemPrompt`，工具收窄放 `tools`，
  模型覆盖放 `AgentProfile.model`；角色不能关闭全局安全底线。
- 来源注释：`基于 sqfcyily/deva apps/desktop/src/main/services/personas.ts`；
  `基于 RooCodeInc/Roo-Code src/core/config/CustomModesManager.ts`。

---

## 6. 外部 Agent 协同

### 候选

| 项目 | Stars | 语言 | 许可证 | 核心机制 | 判断 |
|---|---:|---|---|---|---|
| `agentclientprotocol/agent-client-protocol` | 4752 | Rust | Apache-2.0 | JSON-RPC 2.0、session/update、permission、cancel | **采用为主协议** |
| `agentclientprotocol/rust-sdk` | 249 | Rust | Apache-2.0 | Rust ACP client/agent 类型 | **采用为 Rust 绑定** |
| `coder/acp-go-sdk` | 262 | Go | Apache-2.0 | Go ACP client/agent | Go 侧适配参考 |
| `openclaw/acpx` | 3475 | TS | MIT | 有状态 ACP headless 客户端 | 参考 session 持久化 |
| `cola-io/codex-acp` | 142 | Rust | Apache-2.0 | Codex 运行时 ↔ ACP 桥 | **Codex 适配首选** |
| `BrokkAi/mjolnir` | 122 | Rust | GPL-3.0 | 多 ACP Agent 控制面 | 参考会话/配额，不整体引入 |
| `mco-org/squad` | 858 | Rust | MIT | 多 Agent 终端协作 | 参考协作 UI |
| `formulahendry/acp-ui` | 515 | Vue | MIT | ACP 桌面/移动客户端 | 参考客户端状态机 |
| `vibex-ai/vibex` | 328 | Rust | AGPL-3.0 | ACP 多 Agent 工作台 | 否决：AGPL |
| `openai/codex` | 136584 | Rust | Apache-2.0 | Codex CLI/协议 | CLI 兜底与 ACP 来源 |
| `anthropics/claude-code` | 157221 | TS | NOASSERTION | Claude Code CLI | CLI 兜底，协议以实际输出为准 |
| `earendil-works/pi` | 124074 | TS | MIT | Pi RPC/CLI | CLI 兜底，不再作为内核 |
| `anomalyco/opencode` | 229411 | TS | MIT | OpenCode CLI/ACP 适配 | CLI 兜底 |
| `aaif-goose/goose` | 57041 | Rust | Apache-2.0 | Goose CLI/扩展 | CLI 兜底 |

### 选择理由（辩证）

**ACP 做主协议，CLI 适配器只做兜底。**

- ACP 已经有版本化 schema（`schema/v1/schema.json`），把 `initialize`、
  `session/new`、`session/prompt`、`session/update`、`session/cancel`、
  `session/request_permission` 都定义清楚；还支持流式文本、工具调用、diff、
  审批和 MCP 透传。HIQ 不需要为每个 Agent 重新发明事件模型。
- ACP 官方文档明确 agent 也可以作为 ACP Client 去调用其他 coding agents，
  这正是 HIQ 的“调用 Codex/Claude/Pi 协同”场景。
- `codex-acp` 已有 Rust 桥，可优先验证；Claude Code/Pi/OpenCode/Goose 先走
  CLI 适配器，等其 ACP 适配成熟再切换。这样首版不会因为某个 Agent 没有 ACP
  而卡死。
- 为什么不直接为每个 CLI 写私有 RPC：事件、审批、取消、恢复各写一套，无法
  复用，且版本变化就会碎。
- 为什么不用 mjolnir/vibex 整体：GPL/AGPL 或许可证不匹配；只借控制面设计。
- 安全边界：外部 Agent 是 Collaboration member，不是模型；默认不允许它递归
  派生新的子 Agent；所有权限请求转成 HIQ 审批。

### 迁移边界

- 复用：ACP JSON-RPC 方法、事件类型、权限结果、取消语义。
- 新增：HIQ 外部 Agent 适配器注册表、健康检查、conformance test、CLI fallback。
- 不迁移：任何把外部 Agent 当成本地模型的实现；不做隐式跨机执行。

---

## 7. 调研结论的使用方式

1. 每项能力先落一个“可替换适配器”接口，再落一个首选实现；不在 UI 里直接
   绑死某个第三方。
2. 每个迁移文件头写来源、许可证、改动点。
3. 每个能力至少一条真实端到端验收；只写单测不算完成。
4. 任何“暂不支持”的入口必须隐藏或明确标注，不能点了转圈。
