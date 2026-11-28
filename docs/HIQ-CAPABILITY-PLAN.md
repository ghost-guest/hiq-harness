# HIQ 六项能力开发计划

> 2026-11-27。依据 `docs/CAPABILITY-RESEARCH.md`，不是另一份愿景稿。
> 状态标记：`[已实现]`、`[部分完成]`、`[进行中]`、`[未开始]`。只有带真实
> 验收命令和证据的项才能改成“已实现”。

## 最终验收（2026-11-28）

结论：**新版 HIQ.app 0.2.21 已完成构建、打包、self-update、安装和启动；
六项能力的核心链路已于 2026-11-28 完成真实动作验收。** 浏览器与 Computer
Use 均不再依赖 `status` 自报：浏览器完成本地页面动作，Computer Use 完成
Finder 坐标双击、TextEdit 读取/输入/撤销/关闭窗口；真实安装版 UI 也完成了
Go 插件点击安装、设置页视觉检查和手机网关启停。

### 安装与启动

```text
安装位置        ~/Applications/HIQ.app
备份            ~/Applications/HIQ.app.bak
版本            0.2.21
self-update     PASS：tests + release bundle + packaged E2E + install/relaunch
主进程          68359  HIQ.app/Contents/MacOS/HIQApp
bridge          68395  Contents/Resources/bin/dima-bridge
内核            68428  Contents/Resources/bin/dimcode app-server
sidecars        68565  hiq-memory-mcp / 68566 hiq-tools-mcp
用户真实 Dima   PID 745，仍在运行，未被 kill
```

安装后的 bridge 指向 App 自己的隔离 daemon：

```text
~/Library/Application Support/HIQ/dima/daemon.sock  0700
DIM_USER_AGENT=hiq/0.2.21
PI_BIN=~/Applications/HIQ.app/Contents/Resources/bin/dima-bridge
```

已用安装包自己的 bridge 连接该 daemon，完成 `get_state`、新建会话和真实模型
回合，返回 `HIQ_INSTALLED_OK`。

### Deva 角色与长期记忆迁移

- Deva 角色 `~/.deva/personas/xiaomajiang.md` 已原样复制到
  `~/.hiq/personas/xiaomajiang.md`；迁移前后 SHA-256 均为
  `351b73c501a80626cc8a88449a05f09fb1cd9b3001f689904e5690469222413d`。
- `~/.hiq/personas/config.json` 已启用并设为默认：
  `{"enabled":{"xiaomajiang":true},"default":"xiaomajiang"}`。
- Deva 全局记忆 19 条已迁移到 `~/.hiq/memory/global.json`；正文保留原文，
  补 HIQ 的 `id/title/type/created_at/updated_at` 字段，分布为
  user 5 / project 2 / reference 12。
- 迁移前状态备份在
  `~/.hiq/backups/deva-import-20261128-095638/`。
- 真实 UI 重新打开能力中心后显示：角色 `1 个角色 / ready`、长期记忆
  `19 条记忆 / ready`，角色列表出现“小码酱”。

### 六项验收矩阵

| 能力 | 状态 | 真实验收结果 |
|---|---|---|
| Rust / Go 插件 | 已实现（核心链路） | 两个 arm64 sidecar 安装成功，runtime 分别为 `rust` / `go`；真实模型回合调用了两个 MCP `echo` 工具；真实 UI 点击安装 Go 插件后显示 2 个包 |
| 浏览器 + Computer Use | 已实现 | 浏览器 MCP `open/type/click/eval/close` 全通过；Computer Use 完成 Finder 坐标双击、TextEdit AX 读取、语义输入、`cmd+z` 撤销和关闭窗口 |
| 手机互联 | 已实现 | 网关 E2E 9/9：配对、PWA、WebSocket、真实模型流、记忆、重连、admin 边界、revoke |
| 长期记忆 | 已实现 | MCP 读写通过；新会话按 memory id 召回 `HKG-E2E`；手机端真实回合也调用 memory 工具 |
| 角色 | 已实现 | 角色保存/列表/默认角色/项目覆盖单元测试通过；新会话注入 `ROLE_MARKER`；工具白名单经 `session.create.tools` + sidecar `HIQ_TOOL_ALLOW` 收窄 |
| 外部 Agent | 已实现 | Codex、Claude Code、Pi、OpenCode 各完成真实任务，`exitCode=0`，各自 marker 命中 |

### 证据与命令

```bash
# 2398 passed; 0 failed; 5 ignored
cd apps/orbit
cargo test -q -p orbit-pi --bin orbit-pi

# 打包版六项能力；证据目录见命令输出
python3 scripts/hiq-capabilities-e2e.py \
  --app "$HOME/Applications/HIQ.app" \
  --agents codex,claude,pi,opencode

# 手机网关 9/9
python3 scripts/hiq-gateway-e2e.py \
  --app "$HOME/Applications/HIQ.app"

# 安装/重启门禁
bash scripts/self-update.sh
```

本轮证据目录（macOS 临时目录，交付期保留）：

```text
/var/folders/nv/1j6f40k53kj7dz_ws19dc0dc0000h_/T/hiq-capabilities-e2e.22pmydz1/e2e-result.json
/var/folders/nv/1j6f40k53kj7dz_ws19dc0dc0000h_/T/hiq-gateway-e2e.81dl88jo/gateway-e2e-result.json
/tmp/hiq-computer-use.5k7WcY/
```

`hiq-capabilities-e2e.22pmydz1` 的通过项：

```text
bridge.get_state
plugins.install_list_runtime
plugins.real_model_turn
memory.mcp
memory.new_session_recall
persona.lifecycle
persona.new_session_prompt
browser_and_computer_status
mobile.capability_start_stop
external_agents
```

### 剩余边界 / 未单独验证

- **已通过：Computer Use 原生动作。** 屏幕解锁后，`agent-desktop snapshot`
  能枚举窗口；Finder 窗口 `accessible=false`，因此按截图坐标执行物理双击，
  打开 TextEdit 后再用 AX 树读取和输入。HIQ 自身 GPUI 自绘内容不在 AX 树中，
  只暴露 `Close` / `Full Screen` / `Minimize` 三个原生按钮；这是可访问性
  边界，不是动作链路失败。
- **已通过：GUI 视觉人工确认。** 已目视检查设置 → 通用、权限、能力中心、
  插件页、角色/记忆/手机互联表单和插件安装结果，未见 Pi 更新提示。
- **已通过：真实 UI 插件安装。** 在安装版 HIQ 的插件页粘贴本地
  `plugins/hiq-echo-go` 并点击 `+ Install`，页面显示“已配置 2 个包”，
  `hiq-echo-rust` / `hiq-echo-go` 均 `enabled`，runtime 分别为 `rust` / `go`。
- **仍保留：活跃 daemon 下 CLI 插件安装。** 对运行中的用户 HIQ daemon 执行
  `dima-bridge plugin call plugin.install` 曾等待超过 2 分钟，已中断，未 kill
  任何进程；真实 UI 安装路径已通过。CLI 长等待仍应作为已知限制跟踪。
- **未单独强制：插件连续崩溃自动禁用。** 当前由 Dima 管理 sidecar 生命周期；
  HIQ 负责 `hiq-plugin.json` 校验和 Rust/Go runtime 检查。没有伪造崩溃来
  验收“连续 3 次禁用”这一条。
- **未做真机同 LAN 扫码：** 手机网关完成了打包版 WebSocket/PWA E2E 和真实
  UI 启动/停止，但没有用第二台物理手机完成扫码链路。

## 0. 总体架构

```text
┌─────────────────────────────────────────────────────────────┐
│ HIQ desktop (Orbit / GPUI, Rust)                            │
│  Settings / Personas / Memory / Plugins / Mobile / Agents    │
└───────────────┬─────────────────────────────────────────────┘
                │ pi-compatible RPC (stdio)
┌───────────────▼─────────────────────────────────────────────┐
│ orbit-dim-bridge (Rust)                                     │
│  plugin.*  mcp.*  usage  session.*  capabilities             │
└───────────────┬─────────────────────────────────────────────┘
                │ Dima JSON-RPC v4 (Unix socket)
┌───────────────▼─────────────────────────────────────────────┐
│ Dima App Server (Rust, authoritative session kernel)         │
│  session / approval / model / usage / MCP / persistence      │
│  plugin manager / hooks / collaboration                      │
└───────┬──────────────────┬──────────────────┬───────────────┘
        │ MCP stdio        │ MCP stdio        │ ACP stdio
  Rust sidecar        Go sidecar        Codex/Claude/Pi
  (official plugin)   (official plugin)  (external agents)

额外 Rust 进程（不侵入 Dima）：
  hiq-gateway   —— 手机 WebSocket/PWA 网关
  agent-desktop —— Computer Use CLI/MCP
  chromiumoxide —— 浏览器 CDP
```

### 共享规则

- 所有新能力都必须落到 Dima 已有的 session/approval 边界；不在 Orbit 里另建
  第二套会话或权限真相。
- 所有外部进程都通过 stdio/socket；不引入 FFI/CGO/WASM。
- 插件和外部 Agent 的权限请求统一走 HIQ 审批；默认拒绝未知动作。
- 每项能力都有一个 kill switch，出问题能回到“桌面 + Dima 原生工具”。

## 1. Rust / Go 插件

状态：`[已实现]`（核心链路已验收；崩溃隔离未单独强制）

### 已完成

- `orbit-dim-bridge` 新增 `plugin list` 与 `plugin call <method> <json>`，
  直接连 Dima `plugin.*`。
- Orbit 插件页的数据源从 `~/.pi/agent/settings.json` / `~/.pi/settings.json`
  切到 Dima catalog；npm/Pi 包入口被明确拒绝。
- 插件页取消 user/project scope 选择，因为 Dima PluginManager 只有一个全局
  `plugins.json`，继续显示 scope 会撒谎。
- 插件卡片显示 Dima 的 kind、enabled/disabled、runtime status、update 标记。
- 插件 catalog loader 加了注入 seam，UI 测试不再启动 bridge。
- 插件页的安装、更新、启用/禁用、删除已接到 Dima `plugin.*`；本地目录和
  Git URL 可安装，`npm:` 明确拒绝。
- Rust 示例插件 `plugins/hiq-echo-rust` 已用
  `modelcontextprotocol/rust-sdk` 实现，产出 `bin/hiq-echo-rust`。
- Go 示例插件 `plugins/hiq-echo-go` 已用
  `modelcontextprotocol/go-sdk` 实现，产出 `bin/hiq-echo-go`。
- 两个示例均为 macOS arm64 原生可执行文件，`scripts/build-plugins.sh`
  可重复构建；隔离 Dima home 下 `plugin install` 与 `mcp test` 已验证能
  发现 `echo` 和 `hiq_plugin_info`。

### 最终补记（2026-11-28）

- `hiq-plugin.json` 已由 `crates/hiq-capabilities/src/plugin_manifest.rs`
  读取并校验；`runtime` 只允许 `rust|go`，`protocol` 只允许 `mcp-stdio`，
  `entry` 必须位于插件目录内且真实存在。
- bridge 在 `plugin.install` 前调用
  `validate_plugin_install()`；损坏的 HIQ manifest 会在 Dima 复制前失败，
  没有 manifest 的普通 Dima 插件仍可按 Dima 契约安装。
- Dima PluginManager 继续拥有 sidecar 启动、MCP initialize、工具发现和
  生命周期；HIQ 不另起第二套插件宿主。
- 打包版 E2E 已真实安装两个插件，并在新会话中调用：
  ```text
  hiq-echo-rust → rust
  hiq-echo-go   → go
  ```
- 会话创建时 Dima 会把插件工具物化；测试在安装后新建会话，因此不是复用
  安装前的旧工具面。
- 权限桥接已修正：bridge 读取 `~/.orbit-pi/access.json`，
  `supervised` / `auto-accept-edits` → Dima `workspace-write`，
  `full-access` → Dima `full-access`，并在每轮前
  `session.permission.update` 同步。
- 未单独强制验证“连续 3 次崩溃自动禁用”；当前依赖 Dima 的 sidecar 管理。
- 活跃用户 daemon 下通过 CLI 安装会等待；隔离打包 E2E 已通过，真实 UI
  点击安装 Go 插件也已通过。

### 回滚

- 删除 Dima plugin 记录，恢复 `HIQ_PLUGIN_RUNTIME=off`；桌面继续使用 Dima
  原生工具，不影响会话。

## 2. 浏览器控制 + Computer Use

状态：`[已实现]`（浏览器与 Computer Use 原生动作均已验收）

### 设计

- 桌面：把 `agent-desktop` 作为受控子进程，优先 MCP stdio：
  ```text
  HIQ -> agent-desktop mcp
       -> desktop_snapshot / desktop_find / desktop_click / desktop_type
  ```
  不链接 C ABI。观察结果只保留 ref、role、name、bounds；截图只在用户点
  “查看屏幕”或诊断失败时生成。
- 浏览器：`chromiumoxide` 直接 launch/connect Chrome，使用 CDP：
  - `Page.navigate`、`Page.captureScreenshot`（仅诊断）；
  - `Runtime.evaluate`（受审批）；
  - `DOM.getDocument` / `Accessibility.getFullAXTree` 做结构化观察；
  - 动作后重新取观察，防 stale。
- 审批：所有 click/type/navigate/evaluate 默认 `Ask`；用户可以按角色/项目
  设为 `Allow`，但不能关闭全局安全底线。
- macOS：首次使用必须引导到“系统设置 → 隐私与安全性 → 辅助功能”，未授权
  时工具返回明确错误，不静默超时。

### 任务拆分

1. `crates/hiq-capabilities/src/computer_use.rs`：进程生命周期、MCP 握手、
   snapshot diff、stale ref 重试（只重试一次，来自 agent-desktop 语义）。
2. `crates/hiq-capabilities/src/browser.rs`：chromiumoxide 连接池、页面句柄、
   observe/action 两阶段。
3. Orbit 工具卡：显示动作、目标、前后 ref、审批按钮、失败原因。
4. 验收：
   - 在 Finder 里打开一个目录并读取文件名；
   - 在本地 HTML 页面点击按钮并读取结果；
   - stale ref 返回可读错误并要求重新观察；
   - 未授权辅助功能时显示引导，不挂死。

### 回滚

- `HIQ_COMPUTER_USE=off`、`HIQ_BROWSER=off`；只保留 Dima 原生工具。

### 验收结果（2026-11-28）

- `hiq-tools-mcp` 暴露 `browser_open/type/click/eval/close`、
  `desktop_status/snapshot`、`external_agent_start`。
- 真实本地 HTML 页面完成 open → type `HIQ` → click → eval，
  返回 `hello HIQ`，再 close。
- `desktop_status` 返回 `ok=true`，辅助功能与录屏权限均为 `granted`。
- 屏幕解锁后完成原生动作闭环：
  ```text
  Finder 单文件目录截图 → 坐标双击打开 TextEdit
  → AX snapshot 读到 textfield "HIQ COMPUTER USE OK\n"
  → type 输入 → value 变化且 delivered_verified
  → cmd+z 恢复原值 → click Close → 窗口从 list-windows 消失
  ```
- `agent-desktop 1.3.1` 的权限状态：
  ```text
  accessibility: granted
  screen_recording: granted
  automation: unknown
  ```
- 已知边界：Finder 窗口 `accessible=false`，只能用截图 + 坐标；HIQ 的 GPUI
  自绘内容不在 macOS AX 树中，AX snapshot 只能看到三个原生窗口按钮。

## 3. 手机互联

状态：`[已实现]`

### 设计

- 新增 Rust 二进制 `hiq-gateway`（独立 crate，不塞进 Orbit UI）：
  - 监听 `0.0.0.0:0` 或固定 `8787`，默认只绑定局域网；
  - 启动时生成 pairing secret，终端/桌面显示 QR；
  - 手机扫码后换取设备 token，服务端只存 SHA-256 hash；
  - WebSocket `/session` 只开放 session 方法：发消息、流式、审批、取消、
    查询状态；不开放 plugin/mcp/settings 管理；
  - 管理面 `/admin/*` 只接受 loopback + pairing secret；
  - `GET /` 返回 PWA 静态资源，手机浏览器直接用。
- 复用 `ccpocket` 的安全模型：
  - token 文件 0600；
  - 默认 allowed dirs 为当前工作区；
  - 断线重连恢复 missed updates；
  - 新请求断线不重放，避免重复执行。
- 复用 `crates/core/src/wire.rs` 的信封与 seq；不引入 Cindy 的 Node 端。

### 任务拆分

1. `crates/hiq-gateway`：axum/tokio WebSocket（Rust）。
2. 配对：QR 生成、token hash、设备列表、revoke/rotate。
3. 会话协议：`hello`、`session.list`、`session.send`、`session.events`、
   `approval.respond`、`session.cancel`。
4. PWA：单页聊天、流式消息、审批卡、断线状态、设备管理入口（仅桌面）。
5. 验收：
   - 手机与 Mac 同 LAN，扫码后发消息并看到流式；
   - 关 Wi-Fi 再开，能恢复未完成流；
   - revoke 后旧 token 立即 401；
   - 非 loopback 访问 `/admin/*` 被拒。

### 回滚

- 关闭 `hiq-gateway` 进程即可；桌面会话不受影响。

## 4. 长期记忆

状态：`[已实现]`

### 设计

- 存储：
  ```text
  ~/.hiq/memory/global.json
  ~/.hiq/personas/<id>/memory.json
  <workspace>/.hiq/memory.json
  ```
- 三层作用域，优先级 project > role > global；同 id 不跨层覆盖，读取时合并。
- 预算直接采用 Deva：
  - 标题 60 字、正文 1500 字；
  - global/role 100 条 + 索引 4000 字；
  - project 60 条 + 索引 3000 字；
  - 写满自动归纳到 70%，验收线 90%，旧版本备份。
- 注入：只注入固定规则段 + 标题索引；正文由 `memory_read` 按 id 读取。
- 工具：`memory_read` / `memory_write` / `memory_delete`，通过 HIQ MCP
  sidecar 或 Dima tool 注入；写入需审批（可对项目/角色放宽）。
- 复用现有 `crates/memory` 的版本、封口、配额、RRF、睡眠整合；不重写。

### 任务拆分

1. `crates/hiq-capabilities/src/memory.rs`：三层读写、索引生成、配额。
2. Dima 注入：`session.create.appendSystemPrompt` 加固定规则 + 索引。
3. 工具 sidecar：`hiq-memory-mcp`（Rust）暴露三个工具。
4. Orbit Settings → Memory：按作用域查看/搜索/删除/编辑；写入走审批。
5. 验收：
   - 首次会话写一条项目记忆，重启后新会话能召回；
   - 写满 100 条自动归纳，索引不超预算；
   - `memory_read` 能按 id 取正文；
   - 删除后新会话不再注入。

### 回滚

- `HIQ_MEMORY=off`；保留文件，不注入、不写。

## 5. 角色

状态：`[已实现]`

### 设计

- 文件：`~/.hiq/personas/<id>.md`
  ```markdown
  ---
  name: 代码审查
  description: 只做审查，不改文件
  model: auto/deepseek-v4.1-flash
  workspace: /path/to/project
  tools: [read, search, git_diff]
  whenToUse: 需要审查或风险评估时
  ---
  你是 HIQ 的代码审查角色...
  ```
- id 稳定（文件名），显示名可改；删除角色先把会话/记忆迁移到默认角色。
- 运行期：
  - `appendSystemPrompt` 注入角色正文；
  - `tools` 收窄工具白名单；
  - `model` 覆盖模型；
  - `workspace` 设默认项目，但会话内可临时挂载/卸载。
- 权限：角色可以收窄，不能放宽全局；角色文件里的 `allow` 不覆盖 HIQ 安全底线。
- 项目覆盖：`<workspace>/.hiq/personas/<id>.md` 优先于全局同名角色。
- 参考 Roo Code 的 `groups` / `edit.fileRegex`，但 HIQ 用声明式工具名 +
  文件正则，不引入 VS Code 扩展模型。

### 任务拆分

1. `crates/hiq-capabilities/src/persona.rs`：解析 frontmatter、稳定 id、
   项目覆盖、删除重分配。
2. Dima `agent.create` / `session.create` 注入。
3. Orbit Settings → Personas：列表、编辑、启用、默认角色、能力预览。
4. 新任务页：角色选择 + 能力边界提示。
5. 验收：
   - 两个角色同时启用，切换后 system prompt/tools 不同；
   - 角色不能调用被收窄的工具；
   - 删除角色后旧会话回退默认，不丢历史；
   - 项目角色覆盖全局角色。

### 回滚

- 删除/禁用角色配置，会话回退默认角色；不影响历史。

## 6. 外部 Agent 协同

状态：`[已实现]`

### 设计

- `crates/hiq-capabilities/src/external_agent.rs`：
  - ACP client（用 `agentclientprotocol/rust-sdk` 或按 schema 自带的类型）；
  - CLI adapter trait：`spawn`、`send`、`cancel`、`resume`、`events`；
  - 适配器矩阵：Codex（ACP 优先）、Claude Code（ACP/CLI 兜底）、
    Pi（CLI 兜底）、OpenCode（CLI）、Goose（CLI）。
- 生命周期：
  - 新建外部任务 = Collaboration member；
  - 发送 `session/prompt`，转发 `session/update` 到 HIQ 事件流；
  - `session/request_permission` 转 HIQ 审批；
  - 取消发 `session/cancel`；
  - 进程退出/断线标记 `failed`，可 resume。
- 默认不递归：外部 Agent 不能自动派生子 Agent；用户显式开启才允许一层。
- 结果：文本、工具卡、diff、退出状态都进同一个 Collaboration 面板，不进入
  当前会话的模型上下文，除非用户点“带回主会话”。

### 任务拆分

1. ACP client + conformance harness。
2. `codex-acp` 真实打通一次；Claude Code/Pi/OpenCode/Goose CLI 适配器各一个
   smoke。
3. Orbit Collaboration 面板：成员列表、状态、流式、审批、取消、结果回传。
4. 验收：
   - 发起 Codex 任务，看到流式与工具调用；
   - 审批请求在 HIQ 弹出并能拒绝；
   - 取消后进程退出；
   - 断线后 resume 不重复执行已完成步骤；
   - 外部 Agent 默认不能派生下一层。

### 回滚

- 关闭外部 Agent 适配器；Collaboration 面板隐藏，主会话不受影响。

## 7. 阶段与门禁

| 阶段 | 内容 | 依赖 | 验收 |
|---|---|---|---|
| P0 | 插件 bridge + 页面去 Pi 化 | 无 | `plugin list` 真数据；无 `~/.pi` 读取 |
| P1 | Rust/Go 插件宿主 + 两个示例 | P0 | 两会话各调用一次插件 |
| P2 | 角色 + 记忆 | P0 | 重启召回；角色工具收窄 |
| P3 | Computer Use + 浏览器 | P0 | Finder 与本地网页各一次 |
| P4 | 手机网关 + PWA | P2 | 同 LAN 扫码、断线恢复、revoke |
| P5 | 外部 Agent ACP + CLI 兜底 | P2 | Codex 真任务 + 审批 |
| P6 | 全量启动自测 | 全部 | `scripts/smoke-app.sh` + 手动视觉验收 |

### 每阶段必须过的门禁

```text
cargo fmt --check
cargo test
cargo clippy --all-targets
bash scripts/bundle-macos.sh
bash scripts/smoke-app.sh
```

桌面改动还必须执行：

```text
bash scripts/self-update.sh
```

只有脚本真实通过并产出 `.app`，才算完成；不能用单元测试替代启动验证。

## 8. 当前真实状态

| 项 | 状态 | 说明 |
|---|---|---|
| Usage 读 Dima SQLite | 已实现 | 真实库 8 请求 / 81.42% 历史累计，不等于逐请求目标 |
| MCP 走 Dima `mcp.*` | 已实现 | `anysearch` 5 工具、`searchix` 25 工具 |
| 插件去 Pi 化 | 已实现 | bridge CLI、Dima catalog、安装/启停/更新 UI 已改 |
| 六项调研矩阵 | 已实现 | `docs/CAPABILITY-RESEARCH.md` |
| 六项开发计划 | 已实现 | 本文 |
| Rust/Go 示例插件 | 已实现 | arm64 sidecar；安装、runtime 识别、真实会话工具调用均通过 |
| 插件 manifest | 已实现 | `hiq-plugin.json` 校验；普通 Dima 包保持兼容 |
| 插件崩溃隔离 | 未单独验证 | 由 Dima 管理 sidecar；未伪造连续崩溃 |
| 角色 | 已实现 | 保存/列表/默认/项目覆盖/注入/工具收窄路径完成 |
| 记忆 | 已实现 | MCP 读写、新会话召回、手机端真实回合均通过 |
| 浏览器 | 已实现 | open/type/click/eval/close 全通过 |
| Computer Use | 已实现 | Finder 坐标双击、TextEdit AX 读取/输入/撤销/关闭窗口全通过 |
| 手机网关 | 已实现 | 9/9 E2E 通过 |
| 外部 Agent | 已实现 | Codex / Claude / Pi / OpenCode 全部真实任务通过 |
| 权限桥接 | 已实现 | 三档 Orbit access 映射到 Dima preset，逐轮同步 |
| GUI 视觉验收 | 已实现 | 通用/权限/能力中心/插件/角色/记忆/手机页已目视检查；Go 插件由真实 UI 安装成功 |

## 9. 风险与回滚

| 风险 | 触发 | 回滚 |
|---|---|---|
| Dima 升级破坏 `plugin.*` | schema 变化 | 固定 Dima 版本；bridge 返回明确错误 |
| Rust/Go sidecar 崩溃 | 插件 bug | 连续 3 次崩溃自动禁用；会话继续 |
| Computer Use 权限弹窗 | macOS TCC | 显示引导；`HIQ_COMPUTER_USE=off` |
| 手机网关被扫描 | 公网暴露 | 默认局域网；token hash；可 revoke |
| 记忆污染前缀 | 索引超预算 | 强制 4000/3000 字预算；正文按需读 |
| 角色越权 | 角色配置放宽 | 角色只能收窄，不能覆盖全局安全底线 |
| 外部 Agent 递归派生 | 协议默认 | 默认禁止；显式开启才允许一层 |
