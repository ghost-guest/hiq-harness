# 交接文档：hiq-harness（给接手的 Codex）

> **2026-11-25 基线重置（历史基线）**
> `apps/orbit` 已整体替换为上游最新 `imrj05/orbit@372d16e`（`orbit-pi` /
> `orbit-rpc` `0.2.21`），本地对 Orbit 的二开与 `harnessd` 接缝已全部移除；
> dim 已更新到 `arcships/dim@e5007486`（`0.1.0-alpha.30`）。
> 本文中所有 `0.2.20`、`bridge.rs`、旧 `harnessd` 接缝、旧打包脚本和旧测试数字
> 都是**重置前的历史记录**，不再代表当前代码；当前集成基线见
> `docs/DESKTOP-BASE-DECISION.md`。

> 读这份就够了。想更细的：`docs/KERNEL-FUSION-PLAN.md`（方案原文）、
> `docs/KERNEL-STATUS.md`（1483 行施工日志，每条结论都带文件行号）、
> `IMPLEMENTATION.md`（最初的需求文档）。
> 这份交接的目的是：**你不用重新趟一遍，也不要推翻已经验证过的东西。**

---

## 2026-11-30：0.2.26 Windows 兼容修复（当前）

这一轮处理 GitHub Issue
[#1](https://github.com/ghost-guest/hiq-harness/issues/1) 和
[#2](https://github.com/ghost-guest/hiq-harness/issues/2)，只改 Windows
兼容路径，不改变 macOS 的既有行为：

- **工作区 slug**：`workspace_slug` 先去掉 `\\?\` / `\\?\UNC\` 前缀，再把
  `/`、`\`、`:` 统一替换为 `-`。`D:\work\hiq-data` 落到
  `--D--work-hiq-data--`，不再触发 `os error 123`。bridge 和 harnessd
  都有跨平台回归测试。
- **外部 Agent**：Windows 按 `.exe` → `.cmd` → `.bat` → `.ps1` 查找，
  搜索 PATH、`%APPDATA%\npm`、`%LOCALAPPDATA%\Programs`、WinGet、
  Chocolatey、Volta、Bun 和 pi managed install；`.ps1` 走
  `powershell -File`。
- **控制台黑框**：Rust 统一 `hiq_capabilities::hide_console`，Go beacon
  统一 `hideWindow`，覆盖外部 Agent、Beacon、Dima sidecar、tasklist /
  taskkill、agent-desktop、仓库克隆和移动网关。
- **文件名与重命名**：Explorer / worktree / bug-report 共用 Windows
  非法字符、保留设备名、结尾点/空格和 UTF-16 长度规则；支持只改大小写。
- **通知 / 回收站 / worktree / MCP / Git**：WinRT Toast +
  `MessageBeep`，`IFileOperation` 回收站，Windows 默认
  `.orbit/worktree-setup.ps1`，`taskkill /T` 杀整棵 MCP 进程树，
  Git 注入 `-c core.longpaths=true`。
- **CI**：新增 `.github/workflows/windows-ci.yml`，Windows 发布工作流以它
  作为构建前置门禁。

完整实现位置和平台约定见
[`docs/WINDOWS-SUPPORT.md`](WINDOWS-SUPPORT.md)。发布说明和校验和见
[`docs/RELEASE-0.2.26.md`](RELEASE-0.2.26.md)。

发布产物：

- macOS：`dist/HIQ-0.2.26-aarch64.dmg`，SHA256
  `ea4fb6f4a31c1197e1466aa75a6616409b6dc2c4c890b185c36397dfc2c97d3f`。
- Windows CI：kernel、orbit-rpc、orbit-pi 桌面测试和 Beacon Go 测试
  全部通过。
- Windows 安装包：`HIQ-0.2.26-x86_64-Setup.exe`，SHA256
  `d4a9e67fd31162fee58365257912ec75f0d54ae8331df139026800d34210aabc`。
- Windows 免安装包：`HIQ-0.2.26-x86_64-pc-windows-msvc.zip`，SHA256
  `b422d62fa5dff1af3bbd8bfbb8efc5c52309f534860b9598579ba8c7c69a1ee2`。

---

## 2026-11-29：0.2.25 agent-beacon 集成（历史）

HIQ 内置 [`Asymptote-Labs/agent-beacon`](https://github.com/Asymptote-Labs/agent-beacon)
`v1.3.68`（commit `bb827b99d0ef6089db2e9d6b5c959ed426cc6dd8`，MIT）：

- **Go 启动器**：`plugins/hiq-beacon/main.go` 只负责隔离 `HOME`、设置
  `BEACON_ENDPOINT_LOG` / `BEACON_ENDPOINT_MODE` / `BEACON_TELEMETRY=0`，
  然后原样启动上游 `beacon-hooks pi-event` 或 `beacon mcp serve`。
- **Rust 事件适配**：`crates/orbit-dim-bridge/src/beacon.rs` 把 Dima 的
  session/prompt/tool/message 生命周期翻译成 Beacon 已接受的 Pi-family
  envelope；队列 256、单事件 2 秒超时、异步可丢失、fail-open。
- **MCP**：`crates/orbit-dim-bridge/src/mcp_setup.rs` 用 Dima
  `session.mcp_temporary` 按会话挂载 `hiq-beacon`，不写 system prompt，
  不改项目 `.mcp.json`，不把 Beacon 工具塞进每一轮上下文。
- **数据隔离**：只使用 `~/Library/Application Support/HIQ/beacon`（Windows
  `%LOCALAPPDATA%\HIQ\beacon`），不读写用户已有的 `~/.beacon`；不启用
  Beacon Cloud，不自动安装 Claude/Codex hooks。
- **Skills**：内置上游 `beacon-memory-recall`、`beacon-memory-distill` 两个
  MIT skill（15 个内置 skill，用户已有同名目录时不覆盖）。

验收：`cargo test -q -p orbit-dim-bridge` 11+23 通过；
`beacon-smoke.sh` 覆盖 hooks + 11 个 MCP 工具；新增
`scripts/beacon-e2e.py` 在隔离 Dima daemon 中跑真实模型回合，实际调用
`exec` 与 Beacon `get_memory_context`，并核对 runtime JSONL 的
`session.started` / `prompt.submitted` / `tool.invoked` / `tool.completed` /
`token.usage` / `session.ended`。`RUST_MIN_STACK=16777216 bash scripts/self-update.sh`
6/6 PASS，包含打包、安装、重启和上述 Beacon E2E。完整依据见
[`docs/BEACON-INTEGRATION.md`](BEACON-INTEGRATION.md)。

发布产物：

- macOS：`dist/HIQ-0.2.25-aarch64.dmg`，SHA256
  `50e41b31a7d3d1f14cd216a925231add6caeca72f2c0e77347fae4377326a462`。
- Windows CI：[run 46278356690](https://github.com/ghost-guest/hiq-harness/actions/runs/46278356690)，
  head `c6a11be`，`windows-2022` 成功（25m28s）。
- Windows 安装包：`HIQ-0.2.25-x86_64-Setup.exe`，SHA256
  `7a06f34d754dffd3d4311a4a4e98e9bf6cb16710b9ca7a5f995e4d35c3c8163d`。
- Windows 免安装包：`HIQ-0.2.25-x86_64-pc-windows-msvc.zip`，SHA256
  `2d42d2591bb2f8d3213d98a3e10fbf840a328521d72b6c8cac502c678b414fd7`。
- Windows artifact 已通过 ZIP CRC；免安装 zip 内确认
  `bin/beacon.exe`、`bin/beacon-hooks.exe`、`bin/hiq-beacon.exe` 和
  Beacon 许可证齐全。

---

## 2026-11-29：0.2.22 桌面发布收口（历史）

这一轮把源码版本、安装版、DMG 和 Windows 构建入口统一到 **0.2.22**。

### 已完成并验证

- 安装版 `~/Applications/HIQ.app` 已由 `scripts/self-update.sh` 原子替换并重启；
  `CFBundleShortVersionString = 0.2.22`，`codesign --verify --deep --strict`
  通过。
- 根 workspace `cargo test` 全通过；Orbit 桌面测试
  **2426 passed / 0 failed / 5 ignored**；`harness selftest` 全通过；
  Go 插件 `go vet ./... && go build ./...` 通过。
- `scripts/self-update.sh` 的 packaged E2E 全通过：真实 Dima 模型、
  Rust/Go 插件、XERJ、记忆、角色、浏览器、Computer Use 状态、手机网关、
  自建中继和外部 Agent。
- 生成并挂载验证 `dist/HIQ-0.2.22-aarch64.dmg`；DMG 内 `HIQ.app` 版本
  0.2.22，包含 `Applications` 链接、LICENSE、NOTICE、README，
  ad-hoc 签名完整性通过。SHA256：
  `c29886097b995376abbac8de4193a0f96d0c1980cdf671d9b49be272a5f68fbc`。
- Windows GNU 交叉编译检查通过：桌面层、bridge、gateway、relay、
  MCP、XERJ、外部 Agent runner、desktop launcher 均无编译错误。
- Dima 内核升级到官方 `0.1.0-alpha.30`（release tarball SHA256
  `4cbe4552bd9cf8583a9177e8b58443d89a1a281ad125199ea8cf171de90662fe`，
  `dimcode` 二进制 SHA256
  `33b4be4cc6948894e6ff3b0c0c12836219eaa359cbccb688a5dff5cae190bd54`）。

### Windows 收口

- Windows 不走 Unix socket：Dima 使用 `\\.\pipe\hiq-dim`，gateway 控制面
  使用 `\\.\pipe\hiq-gateway-control`，照 Dima 上游 `dim-client` 的
  named-pipe 方案。
- `crates/hiq-desktop-launcher` 生成用户可双击的 `HIQ.exe`，设置
  `PI_BIN`、`HIQ_DIM_*`、MCP/XERJ/agent-desktop 路径后启动 `HIQApp.exe`。
- Windows `HOME` 优先级已改为 `USERPROFILE` → `HOMEDRIVE+HOMEPATH` →
  `HOME`，避免 Git Bash 的 `/c/Users/...` 被当成原生路径。
- Windows Dima updater 已实现目录切换和完成事件；更新后 UI 回到 Idle 并
  提示版本，下一次 bridge/daemon 启动使用新 runtime。
- `scripts/bundle-windows.ps1` 修正了 `dima-bridge.exe` 的复制名；
  `scripts/installer/hiq.iss` 限制为 x64，支持 Windows 10 1809+
  （用户的 22H2 19045 在范围内）。
- Windows 安装包与 zip 由 `.github/workflows/windows-release.yml` 在
  `windows-2022` 原生 MSVC 环境构建；结果以 GitHub Actions 实际产物为准。
  `v0.2.22` 的 [run 46218586755](https://github.com/ghost-guest/hiq-harness/actions/runs/46218586755)
  已成功（25m24s），产物校验值：
  - `HIQ-0.2.22-x86_64-Setup.exe`：
    `799d9529ad3ef4d14cc5ab3b73d125e8c32b46c37c0d7a4f70daaa9db2aecaad`
  - `HIQ-0.2.22-x86_64-pc-windows-msvc.zip`：
    `db040ceade5d40bc6ac6b0add0564003c641704077aa43f001ec8fad31986a22`

### 发布边界

- macOS DMG 只有 arm64，ad-hoc 签名，未 notarize。
- Windows exe 未签名，SmartScreen 会警告；只支持 x64。
- Windows RTK 只随包附带二进制，不启用 bash 包装器。
- 100x 内置的是 13 个 skill，Node 100x CLI 仍需外部安装。
- Windows GUI 仍需实体机器手测；CI 只能证明构建、打包和 Rust 编译通过。

---

## 2026-11-29：RTK 内置（当前）

用户要求把 `rtk-ai/rtk` 集成进 HIQ，必须用 Rust/Go，且不能影响前缀缓存。
结论和完整依据见 [`docs/RTK-INTEGRATION.md`](RTK-INTEGRATION.md)。

**接入方式**：不走 MCP，不改工具定义。HIQ 自带一个 Rust 包装器
`crates/hiq-rtk-shell`，安装为
`Contents/Resources/bin/hiq-shell/bash`；`orbit-dim-bridge` 启动 HIQ 自己的
Dima daemon 时写入 `exec-shell.json`，把 Dima 的 `exec` shell 指到它。
包装器只在 `-c` / `-lc` 时调用 `rtk rewrite -- <script>`，按 RTK Pi 扩展
`hooks/pi/rtk.ts:20,40-52,120-129` 的协议：2 秒超时、只接受 exit 0/3、
已带 `rtk ` 或 `RTK_DISABLED=1` 时跳过、任何异常 fail-open。RTK 的
`rewrite_cmd.rs:111-123` 说明 0/3 输出改写、1/2 不输出；Dima 的
`host_platform.rs:1892-1948` 固定构造 `shell -lc`，`:2668-2714` 只接受
basename 为 bash/zsh/sh/dash/ksh 的 shell，所以包装器文件名必须是 `bash`。

**缓存口径**：RTK 不修改 system prompt、工具数组、工具顺序或历史前缀，
只可能缩小当前工具结果 `d`。因此它不会降低 `P / (P + d)`，但不能单独把
短会话推到 99.5%；那仍取决于 `P` 的长度和 128-token 块对齐。不要把这个
改动当成缓存命中率的替代方案。

**许可证**：只打包 `rtk-oss`（Apache-2.0，hook core + 命令过滤器），
不打包含 BUSL-1.1 compression engine 的完整版。`scripts/fetch-rtk.sh`
固定 `v1.2.1` 并校验上游 `checksums.txt`；二进制不进 Git，许可证放在
`vendor/licenses/rtk-LICENSE` 并随 App 打包。

**验证**：`cargo test -q -p hiq-rtk-shell`、`cargo test -q -p orbit-dim-bridge`、
包装器真实 `git status` smoke、`bash scripts/self-update.sh`，以及安装版
`host.exec_shell.get` 的 `executablePath` 指向
`.../Resources/bin/hiq-shell/bash`。

---

## 2026-11-28 晚：XERJ 内置（当前）

`xerj-org/xerj@v1.0.0-rc.105` 以官方 Rust MCP 插件形式接入 HIQ，不 fork
引擎、不重写协议：

- `crates/hiq-xerj` 只做薄 launcher：定位 `xerj`、确保本地节点就绪、设置
  `XERJ_URL`，然后 `exec xerj mcp`，把上游 25 个工具原样交给 Dima。
- 节点用上游 `--detach` 启动，客户端断开不会带走节点；`--port` 会同时占用
  BASE/BASE+1/BASE+2，因此 launcher 先探测连续三个空闲端口，再从
  `node.launch.json` 读取实际端口。
- 数据目录固定在 `~/Library/Application Support/HIQ/xerj`；`XERJ_DISABLE_FEEDBACK=true`
  关闭上游 field-report / corpus-feedback 网络上报。
- 无角色会话自动挂载全部 XERJ 工具；角色有工具白名单时，只有明确包含
  `xerj_*` 才挂载，避免 `xerj_autoindex_remove` 等写工具绕过角色边界。
- 插件包在 `plugins/hiq-xerj/`（`hiq-plugin.json` + `dim-plugin.json` +
  `mcp.json`）；`scripts/fetch-xerj.sh` 从上游 release 下载并校验 SHA256，
  二进制不进 Git。引擎源码 Apache-2.0；上游 release 二进制含专有 Query-1
  model crates，但默认不启用 `--facts-model-dir`。

验收：`cargo test -q -p hiq-xerj`、`cargo test -q -p orbit-dim-bridge`、
`scripts/self-update.sh` 全通过；打包 E2E 实测 launcher → 节点 → autoindex →
MCP `xerj_search`，安装版 `HIQ.app` 内可见 `hiq-xerj`/`xerj`，真实会话的
`xerj mcp` 由 HIQ Dima daemon 拉起。

## 2026-11-28 晚：记忆三层 + 缓存命中率收口（当前）

### 1. 记忆用哪个开源项目的形式

不是自研。记忆协议来自两层上游：

- **作用域/预算/索引与正文分离**：`sqfcyily/deva@013c5d7`
  `apps/desktop/src/main/services/memory.ts:7-24`（global/role/project 三层；
  标题与正文分离，正文按 id 读取），`:64-72`（标题 60 字、正文 1500 字；
  全局/角色索引 4000 字、项目索引 3000 字；100/60 条上限）。
  `listing.ts:1-15` 进一步说明它为什么把清单放在消息尾部且只发增量：
  清单若写进 system prompt，记一条记忆就会让整段历史缓存失效。
- **core / deferred / recall 分层**：`letta-ai/letta-code@1b2c66b`
  `src/agent/prompts/letta_root_memfs.md:26-35`（core memory 常驻但必须精简）、
  `:97`（recall 永不注入，按需检索）。HIQ 落成
  `core`（正文常驻）、`index`（只注入标题，默认）、`archive`（不注入，只按需列标题）。

实现：`crates/hiq-capabilities/src/memory.rs` 的 `MemoryTier` /
`render_scope`；MCP 在 `crates/hiq-memory-mcp/src/main.rs`；UI 在
`apps/orbit/crates/orbit-pi/src/app/capabilities_ui.rs`。三层共享 Deva 原有
字符预算，所以加层不会增加每轮固定成本。

当前 `~/.hiq/memory/global.json` 是 19 条、全部 `index`（标题合计 1140 字，
正文合计 3556 字）；`core`/`archive` 都是 0。默认每轮只带标题索引，正文由
`memory_read` 按 id 召回。UI 每页 6 条，可逐条切成核心/索引/归档。

这里没有照搬 Deva 的“清单附在消息尾部、只发增量”：Dima 的
`appendSystemPrompt` 只在 `session.create` 生效，而当前索引只有 1140 字，
且在会话内不变化。把它放在 system 边界可以让每轮都复用同一段缓存；代价是
会话中途改记忆要新开会话才生效。若以后要求“会话内实时增删记忆且不重置前缀”，
再按 Deva `listing.ts` 的做法把清单移到消息尾部并做增量 diff，不要自己另写。

### 2. 缓存命中率：真实 Dima wire 的结论

先抓了 Dima 真正发到 HTTP 层的请求体（不是它内部 `model/call` 事件）：

```text
POST /v1/chat/completions
{"model":"auto/deepseek-v4.1-flash","max_tokens":8192,"stream":true,
 "messages":[... 9 条 ...],"tools":[... 25 个 ...]}
```

这证明代理按顶层 `max_tokens` 改写为 `1` 的做法是有效的。Dima 还会先发一个
2 条消息、无工具的标题生成请求；它不属于会话前缀，现已跳过预热
（`crates/hiq-proxy/src/lib.rs::prime_body` 的 `has_tools || has_history`）。

代理逐轮预热的来源仍是 **Octet** `crates/octet-agent/src/cache_warmer.rs` +
**pi** `packages/ai/src/cache-warming.ts`：原样重放 body，只改
`max_tokens=1`。代理与正式请求同 User-Agent、同 headers、同 session
affinity；health 里的 `session_affinity_prefix: hiq` 只是前缀，实际 key 由
`derive_session_affinity` 按「显式 session id → model + system + 第一条真实
user 消息」逐请求生成。

真实生产回合（`~/Applications/HIQ.app` → HIQ daemon → `hiq-proxy:3437` →
Magpie，2026-11-28 12:35）：

```text
代理 health：requests=2, warms=1
标题请求（不预热）  in=521     cache_read=0
预热请求            in=37341   cache_read=0       out=1
正式请求            in=93      cache_read=37248   → 99.751%
```

口径：Magpie `~/.config/magpie/usage.jsonl`，`agent=hiq`，单 session
`<redacted>`；`in` 是未命中输入，`cache_read` 是命中输入；
`99.751% = 37248 / (37248 + 93)`。预热行不计入 App 的会话用量；它不是用户
回合，不能和正式请求混在一起报平均。

短会话的物理上限也要说清：本机 DeepSeek 路由的缓存块是 **128 token**
（例如 `13824 = 108×128`、`37248 = 291×128`）。14K 前缀即使预热完美，
正式请求也只能落在 128 的整数倍上，实测 `13952/14026 = 99.47%`；要稳定
≥99.5%，上下文需要约 **25.6K token 以上**（`128 / 0.005`）。这不是代理没
生效，是块对齐。`docs/CACHE-HIT-RATE-LAW.md` 已补这一条。

### 2.1 输出预算：8192 导致“推理吃满、正文为空”

2026-11-28 16:22:35 的真实失败（Magpie `usage.jsonl`，session
`hiq-b3a1e434…`）：`in=13`、`cache_read=63104`、`out=8192`、
`reasoning=8192`、`ms=56163`、`status=502`。OpenCode Go 返回
“an empty reply … cut at its length, the whole output spent on reasoning”。
缓存命中率 99.98%，所以这不是前缀缓存问题。

对照 Codex：`openai/codex` 的 `codex-rs/codex-api/src/common.rs:408`
`ResponsesApiRequest` 没有 `max_output_tokens` 字段，Codex 不设输出上限，
由 provider 按模型预算决定。HIQ 的 `resources/dima-models.json` 当时声明
`maxOutputTokens: 16384`，却在 `config.maxTokens` 写死 `8192`，Dima 把它
原样发成 Chat Completions 的 `max_tokens`（见上一节的真实 wire）。

HIQ 不采用固定超大输出预算，也不在 harness 自己的请求构造里注入
`max_output_tokens`。`resources/dima-models.json` 保留 Dima 的模型声明
`maxOutputTokens: 16384` 与 `config.maxTokens: 8192`，实际输出上限由 Dima /
provider 依据模型与当前输入预算决定。桌面主路径不手写 `max_output_tokens`；
如果第三方 provider 产生这个扩展字段，它不属于 HIQ 的请求契约，不能拿它当
缓存或输出预算的实现手段。

`max_tokens` 不参与前缀字节，proxy 预热仍只改这一字段为 1，因此缓存键不变。

### 3. 11 轮真实会话复核

12:44–12:46 用安装版的同一条桌面后端链路
（`dima-bridge → dimcode → hiq-proxy:3437 → Magpie`）跑了 11 个用户回合：
第 1 回合用 bash 只读两个大文件的前 300 行，后 10 回合只做纯文本校准。

```text
用户回合             11
正式模型请求         16   （首回合含 6 个模型步；out>1 且 tools 非空）
正式请求加权命中     515840 / (515840 + 1100) = 99.7872%
正式请求最低         99.6213%
正式请求 ≥99.5%      16/16
预热请求             16   （out=1；不计入正式平均）
标题请求             1    （无 tools；不预热、不计入正式平均）
proxy 累计           requests=22, warms=17, warm_failures=0
                     （含 12:35 的旧会话；本轮正式 16、预热 16）
```

正式请求逐条：`99.835, 99.762, 99.621, 99.952, 99.701, 99.967, 99.759,
99.661, 99.944, 99.846, 99.748, 99.651, 99.932, 99.835, 99.737, 99.640`。
这不是只看首次请求：首回合的第一条正式请求就已经是 99.835%，之后 15 条
全部 ≥99.62%。前缀约 33K token 时，128-token 块的理论上限也正好在 99.6% 附近；
要到 99.8% 需要更长的稳定前缀，或做块对齐，不能靠再调阈值。

### 4. 这一轮修掉的接线问题

- `ensure_dim_daemon`：旧 daemon 忙时不再把新 identity 写回去，避免“明明
  没换配置，下次启动却以为已经换过”。
- `scripts/self-update.sh`：更新时同时停掉 HIQ 自己的旧 dimcode daemon 和
  旧 `hiq-proxy`；只按 HIQ socket 路径匹配，不碰用户的 Dima.app。
- self-update 实测：`2398 passed / 5 ignored`，release 打包与 packaged E2E
  全部 PASS，已原子安装到 `~/Applications/HIQ.app`。

---

## 2026-11-28 六项能力最终交付（上一轮）

`~/Applications/HIQ.app` 已由 `scripts/self-update.sh` 更新到 **0.2.21** 并
启动。self-update 自身已跑完内核测试、release 打包、打包 E2E、原子安装和
重启，输出：

```text
PASS self-update：tests + release bundle + packaged E2E + install/relaunch
已安装：/Users/mac_522/Applications/HIQ.app
旧版备份：/Users/mac_522/Applications/HIQ.app.bak
已启动：/Users/mac_522/Applications/HIQ.app
```

当前进程（2026-11-28 12:35；PID 会随重启变化，用户原本的 Dima PID 745
仍在，未 kill）：

```text
77624  ~/Applications/HIQ.app/Contents/MacOS/HIQApp
77726  ~/Applications/HIQ.app/Contents/Resources/bin/dima-bridge
77729  ~/Applications/HIQ.app/Contents/Resources/bin/hiq-proxy
77755  ~/Applications/HIQ.app/Contents/Resources/bin/dimcode app-server
```

安装版 daemon：

```text
~/Library/Application Support/HIQ/dima/daemon.sock   0700
DIM_USER_AGENT=hiq/0.2.21
PI_BIN=~/Applications/HIQ.app/Contents/Resources/bin/dima-bridge
```

### Deva 角色与长期记忆

Deva 的“小码酱”角色已原样迁入 HIQ：

```text
源文件    ~/.deva/personas/xiaomajiang.md
目标      ~/.hiq/personas/xiaomajiang.md
SHA-256   351b73c501a80626cc8a88449a05f09fb1cd9b3001f689904e5690469222413d
配置      enabled=true, default=xiaomajiang
```

Deva 全局长期记忆 19 条已迁入 `~/.hiq/memory/global.json`，正文保留原文，
补齐 HIQ 的标题/类型/时间字段；迁移前备份在
`~/.hiq/backups/deva-import-20261128-095638/`。真实 UI 刷新后显示
“1 个角色 / ready”和“19 条记忆 / ready”，角色列表可见“小码酱”。

### 验收结论

| 能力 | 状态 | 证据 |
|---|---|---|
| Rust / Go 插件 | 已实现（核心链路） | 打包 E2E 安装两插件，runtime `rust` / `go`；真实模型回合调用两个 `echo` 工具；真实 UI 点击安装 Go 插件后显示 2 个包 |
| 浏览器 | 已实现 | 本地 HTML 页面 open → type → click → eval → close，结果 `hello HIQ` |
| Computer Use | 已实现 | Finder 坐标双击打开 TextEdit；AX 读取、语义输入、`cmd+z` 撤销、关闭窗口全通过 |
| 手机网关 | 已实现 | 9/9：PWA、一次性配对、token hash、WebSocket、真实模型流、记忆、重连、admin 边界、revoke |
| 记忆 | 已实现 | MCP 读写；新会话按 id 召回 `HKG-E2E`；手机端真实回合也调用 memory |
| 角色 | 已实现 | 保存/列表/默认/项目覆盖；新会话注入 `ROLE_MARKER`；工具白名单走 `session.create.tools` + `HIQ_TOOL_ALLOW` |
| 外部 Agent | 已实现 | Codex / Claude Code / Pi / OpenCode 四个真实任务全部 `exitCode=0` |
| GUI 视觉 + 手机启停 | 已实现 | 通用/权限/能力中心/插件/角色/记忆/手机页已目视检查；手机网关由 UI 启动并调用 `mobile.stop` 收尾 |

安装后的 bridge 已连接 App 自己的 daemon，完成 `get_state`、新建会话和真实
模型回合，返回 `HIQ_INSTALLED_OK`。

### 证据与复跑

```bash
# Orbit：2398 passed; 0 failed; 5 ignored
cd apps/orbit
cargo test -q -p orbit-pi --bin orbit-pi

python3 scripts/hiq-capabilities-e2e.py \
  --app "$HOME/Applications/HIQ.app" \
  --agents codex,claude,pi,opencode

python3 scripts/hiq-gateway-e2e.py \
  --app "$HOME/Applications/HIQ.app"
```

本轮结果文件：

```text
/var/folders/nv/1j6f40k53kj7dz_ws19dc0dc0000h_/T/hiq-capabilities-e2e.22pmydz1/e2e-result.json
/var/folders/nv/1j6f40k53kj7dz_ws19dc0dc0000h_/T/hiq-gateway-e2e.81dl88jo/gateway-e2e-result.json
/tmp/hiq-computer-use.5k7WcY/
```

Computer Use 的完整动作链路：

```text
Finder 单文件目录截图 → 坐标双击打开 TextEdit
→ AX snapshot 读到 textfield "HIQ COMPUTER USE OK\n"
→ type 输入 → value 变化且 delivered_verified
→ cmd+z 恢复原值 → click Close → 窗口从 list-windows 消失
```

验证用手机网关已通过 `capability call mobile.stop` 停止（`stopped: 94117`），
没有直接 kill 用户进程。

### 仍保留的边界

- **HIQ 自身 GPUI 内容不可 AX 遍历**：macOS AX 树只暴露三个原生窗口按钮；
  这不影响 Computer Use 操作其他原生应用，但 HIQ 内部控件不能靠 AX 驱动。
- **Finder 窗口 `accessible=false`**：只能截图 + 坐标，无法直接按 AX ref 操作。
- **活跃 daemon 下 CLI 插件安装**：对运行中的用户 HIQ 执行
  `plugin.install` 曾等待超过 2 分钟，已中断，未 kill 进程；真实 UI 点击
  安装已通过，CLI 长等待仍作为已知限制跟踪。
- **插件连续崩溃自动禁用**：没有伪造崩溃去强制验证这条边界；当前由 Dima
  管理 sidecar 生命周期。
- **真机同 LAN 扫码**：手机网关完成了打包版 WebSocket/PWA E2E 和真实 UI
  启停，但没有用第二台物理手机完成扫码链路。

NSH 一比一重构仍只完成评估（`docs/NSH-EVALUATION.md`），没有动实现，
等待用户确认后再开始。

---

## 2026-11-27 用量统计 + MCP 收口（上一版）

这一轮解决两件事：**Usage 不再读 Pi 的 JSONL，而是读 Dima 的权威
SQLite**；**MCP 管理页不再读 Pi 的 `mcp.json`，而是走 Dima 的 `mcp.*`
RPC**。两个改动都在真实 Dima 数据/真实 bridge 上验过。

### 1. Usage：Dima SQLite 是唯一生产数据源

数据源：

```text
~/Library/Application Support/Dima/runtime/dimcode.sqlite
```

入口在 `apps/orbit/crates/orbit-pi/src/usage/collect.rs`：如果数据库存在，
`UsageScanner::start()` 走 `ScanBackend::Dima`；不存在才回落到旧 JSONL
扫描器。数据库以只读 + `busy_timeout(2s)` 打开，Dima 正在写 WAL 时 Usage
页不会写库，也不会因为一次 checkpoint 锁住就整页失败。

解析器：`apps/orbit/crates/orbit-pi/src/usage/collect/dim.rs`。读取：

- `session_catalog`：会话 id、cwd、更新时间、preview
- `session_metadata`：标题
- `agent_sessions`：创建时间
- `timeline_events`：`model/call`、`model/usage`、`step/model-output-end`、
  `step/tool-use-start`、`step/tool-result`、`input/message`、`turn/end`

Token 语义（Dima 的 `promptTokens` 是包含缓存的完整 prompt）：

```text
input       = promptTokens - cacheReadTokens   // 未命中缓存的输入
output      = completionTokens
cache_read  = cacheReadTokens
cache_write = cacheWriteTokens
total       = totalTokens
reasoning   = reasoningTokens                   // output 的子集，不重复加总
```

缓存命中率仍按 Orbit 既有定义：

```text
cache_read / (cache_read + input + cache_write)
```

**跨 session 隔离**已经修掉：`model/call`、`model/usage`、tool 事件里的
request id / call id 只在单个 Dima session 内唯一，所以所有映射都以
`(session_index, request_id)` 或 `(session_index, call_id)` 为键，
`last_models` 也按 session 分开。两个会话复用同一个 request id 时不会
串模型、串耗时、串 outcome。

真实库校验（2026-11-27）：

```text
requests      8
prompt        180,473
input         33,529
cache_read    146,944
cache_write   0
output        4,991
reasoning     2,090
total         185,464
cache hit     81.42%
```

这是当前历史会话的真实命中率，不是统计 bug；99.5% 的缓存目标仍按
`docs/CACHE-HIT-RATE-LAW.md` 的逐请求口径处理，不要和会话累计混读。

### 2. 会话切回/重启后不归零

`crates/orbit-dim-bridge/src/dim_store.rs` 新增只读
`usage_for_session(session_id)`：按 `model/usage` 事件重算累计量，并保留
最新一次 `promptTokens` 给上下文仪表。`create_session` 与
`switch_session` 后都会 `hydrate_usage()`；bridge 的
`get_session_stats` 同时返回：

```json
{
  "contextUsage": {"tokens": 33104, "contextWindow": 256000, "percent": 12.93},
  "tokens": {"input": 33529, "output": 4991, "cacheRead": 146944,
             "cacheWrite": 0, "total": 185464}
}
```

真实 RPC 验证（临时 Orbit 会话头 + 真实 Dima 会话 id）：

```text
switch_session(A) → 185,464 tokens / 12.93% context
switch_session(B) → 0 tokens / 0.0% context      // 不串会话
```

`model/usage` 也会更新当前 step usage，`last_step_message` 与持久化
assistant message 都带 usage，因此消息气泡和会话详情页的数据来源一致。

### 3. MCP：全部迁到 Dima

后端入口：`apps/orbit/crates/orbit-pi/src/mcp/dima.rs`。不再读写
`~/.pi/agent/mcp.json` 或 `<project>/.pi/mcp.json`；Dima 拥有配置、
连接生命周期、OAuth 凭据和工具发现。

- 管理页读取 Dima 的 catalog / redacted configuration
- 编辑走 `mcp.save` / `mcp.update` / `mcp.remove` / `mcp.set_enabled`
- scope move 走 `mcp.move`
- OAuth 是两段式：`mcp.auth.start` → 打开授权页 → 粘贴 callback URL →
  `mcp.auth.complete`；取消走 `mcp.auth.cancel`，登出走
  `mcp.auth.logout`
- 非 plugin 且 enabled 的 server 用 `mcp.test` 探测；不再用
  `mcp.inspect`，因为后者在没有活跃 Dima 会话时会返回空 connections，
  页面会误报未连接。探测超时 45 秒，返回的工具描述只保留工具名

`mcp.import-pi` 只做一次性旧配置迁移：Dima 已有 server 或
`~/.hiq/mcp-import-pi.json` 存在时跳过。**不要删除这个 marker**，否则
可能重复导入。当前已导入：

```text
anysearch  connected  5 tools
searchix   connected  25 tools
errors     []
```

复验命令（不需要 GUI）：

```bash
dist/HIQ.app/Contents/Resources/bin/dima-bridge mcp probe "$PWD"
```

### 4. Dima 语义差异的 UI 收口

Dima 没有 Pi 的 `exposure` 概念，plugin scope 的配置只读。因此：

- Dima server 行不再显示 exposure chip
- Dima 编辑弹窗不再显示 exposure 单选；Pi/测试后端仍保留
- plugin MCP 行只保留“测试连接”，隐藏启停/编辑/删除；键盘 Enter 打开
  编辑器也会被拒绝并提示只读

这样页面不会展示“看起来能改、保存后被 Dima 忽略”的控件。

### 5. 本轮测试与验收

```text
cargo test -p orbit-pi mcp    → 64 passed, 1 ignored, 0 failed
cargo test -p orbit-pi usage  → 73 passed, 0 failed
```

`dist/HIQ.app` 已重建并在锁屏状态下启动，主进程与 `dima-bridge` 子进程都
正常存活。**GUI 视觉验收尚未完成**：当前 macOS
`CGSSessionScreenIsLocked=Yes`，`cua.getApp("HIQ")` 会超时；解锁后需看：

- Usage 页显示上面的真实数字，切会话不归零
- MCP 页显示 `2/2`、两个 server 均 connected
- 展开 `searchix` 能看到 25 个工具，`anysearch` 能看到 5 个
- Dima 行不再出现 exposure，plugin 行没有启停/编辑/删除

### 6. 关键文件

```text
apps/orbit/crates/orbit-pi/src/usage/collect/dim.rs
apps/orbit/crates/orbit-pi/src/usage/collect.rs
apps/orbit/crates/orbit-pi/src/usage/model.rs
apps/orbit/crates/orbit-pi/src/mcp/dima.rs
apps/orbit/crates/orbit-pi/src/mcp/manager.rs
apps/orbit/crates/orbit-pi/src/app/mcp_ui.rs
crates/orbit-dim-bridge/src/dim_store.rs
crates/orbit-dim-bridge/src/main.rs
```

---

## 2026-11-24 08:xx 缓存 V9：先证明「40K 前缀到不了 99.5%」，再给能到的那条路

完整推导、开源对照表、四方案实测见 **`docs/CACHE-HIT-RATE-LAW.md`**。
这里只留结论和本轮改动，免得下一手重复推导。

### 1. 定律（先算再改）

前缀缓存按 64 token 块命中，`命中率 = P / (P + d)`，`99.5% ⇔ d ≤ P/199`。
40K 前缀的预算是 **201 token**，而一条 `tool_calls` 自己就要 100–270。
所以「除首次外每轮 99.5%」在 40K 前缀下**等价于「工具结果只能是收据」**，
不是实现难度问题。

### 2. 本机横向对照（同一口径，可复现）

`python3 scripts/cache-bench-by-agent.py`（Magpie 全量日志，按 prompt 分档中位数）：

```text
agent                20-50K            50-100K           100-200K          200K+
codex            94.19% (98)       95.77% (892)      98.86% (2574)     99.31% (1610)
pi               96.10% (1679)     98.67% (3316)     99.46% (3864)     99.83% (2008)
deva             94.47% (334)      98.18% (917)      99.28% (1461)     99.75% (1851)
hiq              98.10% (214)      98.13% (28)       -                 -
```

**20–50K 档 hiq 已经是最好的**；99.5% 只出现在 200K+ 档。之前拿 Codex/dima
的长会话来比 hiq 的短会话，比的是前缀长度，不是 harness 质量。

### 3. 本轮落地：逐轮预热（方案 C）

来源：Octet `crates/octet-agent/src/cache_warmer.rs`（"The ONLY semantic
request change"：原样重放 body，只改 `max_tokens`）+ pi
`packages/ai/src/cache-warming.ts`。既有的一次性预热只覆盖首轮，而工轮会
让 body 增长；现在每轮发正式请求前，把**同一份 body** 以
`max_tokens=1` 重放一次，把这一轮的增量写进上游缓存，正式请求再读就是命中。

代码：`crates/engine/src/core/engine/turn_loop/model_step.rs`
`cache_prime_due` / `cache_body_fingerprint`；`Session.cache_warm_body`
记录「已经暖过的 body 指纹」（`max_tokens`/`stream` 归一，成功才写，
失败回落到原有 60s 退避）。开关 `HIQ_CACHE_PRIME_TURNS=on|off`，
`scripts/run-hiq.sh` 与 `scripts/bench-solve.sh` 默认 on。

实测（原句、真上游、前缀 38.3K）：

```text
正式请求 99.86 / 99.77 / 99.87 / 99.87 / 99.75 / 99.74 / 99.84   ← 7/7 ≥99.74%
预热请求 95.92 / 96.46 / 96.86 / 99.15 / 98.85 / 98.96            ← out=1
```

代价必须写清：每轮多一个 RTT（约 +3s），输入成本约 +80%，总 token 不变。
**两个口径别混**：App「用量」页（`harnessd` 的 `usage` 事件）只算正式请求，
实测 7/7 ≥99.72%、平均 99.84%，没有 0% 冷启行；Magpie 代理日志会把预热也
记成一次调用（`out=1`），于是「一高一低」交替，那是代理的口径，不是产品口径。
**不要这项指标就 `HIQ_CACHE_PRIME_TURNS=off`。**

### 4. 别做的事

- 不要再压工具结果去追 99.5%：`HIQ_TOOL_BUDGET=800` 实测把回合数从 7 拉到
  19，逐请求也只有 98.5–99.4%（V7 已经踩过一次「裁剪→取回」自噬）。
- 不要换上游、不要依赖 Magpie/cc-switch 的私有字段。
- 不要把「会话累计」和「逐请求」混着报；冷启动那一行单独看。

### 5. 稳定性：一次失败不能把整场预热关掉（实测踩到）

第一版把「已暖过的 body」记在**成功之后**，于是遇到一次 `200` 但客户端解析
不了的预热响应（`max_tokens=1` 在 reasoning 路由上出现过），
`cache_warm_ok=false` 就让后面所有轮次都不再预热——一次抖动，整场掉回 96%。

改法两条，都不引入新阈值：

1. **按 body 记账，尝试即记录**：每个不同的 body 只尝试一次，
   `cache_prime_due(prime_turns, last_body, body)` 不再依赖 `cache_warm_ok`。
   这样一个坏响应最多毁掉一轮，不会传染整场。
2. **有界重试一次**：同一 body 最多发两次预热（仓库既有约定：失败要有
   限次重试，`CACHE_WARM_FAILURE_BACKOFF` 管的是 TTL 那条路）。
   诊断开关 `HIQ_CACHE_DEBUG=1` 把每次判定和失败原因打到 stderr。

复测（连续两次，真上游，原句）：

```text
run1  REAL 99.85 99.75 99.75 99.70 99.97 99.76    min 99.70  avg 99.80
run2  REAL 99.69 99.85 99.72 99.89 99.79          min 99.69  avg 99.79
预热失败次数：0 / 0
```

### 6. 规约入档

`AGENTS.md` 新增「缓存优化专项规约」：必须给开源文件+行号、禁止自造阈值、
不许换上游、报数字必须报口径。违反视为返工。

---

## 2026-11-24 04:xx 缓存 V8：把「稳定前缀」做大，并修掉短会话误判

V7 之后的实测暴露了两件事：工具结果被 1% 预算裁剪后模型会再取回
（自噬）；技能目录在 271 个技能时退化成「只有名字」。V8 按开源实现把
这两处一起修掉，并把探针的统计口径修正为「只算本会话」。

### 1. 工具结果：32 KiB 上限，不再按 1% 前缀裁剪

来源：Reasonix `internal/runtime/agent/agent.go:39-43`
（`MaxToolOutputBytes = 32 * 1024`）与
`tool_output_spill.go:50-60`（先落全量，再决定是否换指针）。

落点：`crates/engine/src/core/engine/context.rs` 的
`ToolResultBatchBudget`。单条结果在 32 KiB 以内原样内联；超过时才走
Full → Summary → DiskRef。实测 3 请求探针里 3.5 KB 的 README 结果直接
内联 760 token，**没有**再出现 `retrieve_tool_result` 的第二次取回。

### 2. 技能目录：Codex 的 2% 预算 + round-robin 字符分配

来源：Codex `ext/skills/src/render.rs:23-27`（2% 窗口、上限 10,000 token）
与 `render.rs:389-481`（`allocate_skill_lines` /
`allocate_description_chars`）。

上一版把 2% 预算接上了，但保留了一个自造的「每个技能至少 40 字符」
门槛；271 个技能时 `desc_avail < 271 × 40`，于是整块退化成纯名字
（6.7K 字符）。V8 删掉这个门槛，改为 Codex 的逐字符 round-robin：
先保证每个技能拿到名字，再把剩余预算一字符一字符地分给描述。

实测（1M 窗口，`HIQ_SKILLS_CATALOG` 默认开启）：

```text
技能块            6,738 → 38,104 chars
带描述的行        1 → 272
首个真实用户请求  99.77% → 99.87%
```

`Use when:` 触发词仍然优先于摘要保留（`IndexRow::render_description_chars`），
只是预算分配本身换成了 Codex 的算法。

### 3. 压缩保留：Dim 的 25% / 50%

来源：Dim `crates/dim-agent-capabilities/src/context_policy.rs:84-99`。
压缩后保留 25% 原文、总投影不超过输入预算的 50%。落点
`crates/engine/src/compaction.rs`。

### 4. 工作区切换：新开一份技能清单，不覆盖旧字节

Codex 在压缩后走 `build_initial_catalog` 重新开清单
（`ext/skills/src/catalog_delta.rs`）。V8 给 `Engine` 记录
`skills_catalog_workspace`；workspace 变了就重新渲染并在**尾部追加**，
旧清单继续留在历史里。回归测试
`workspace_change_starts_a_fresh_skills_catalog_listing`。

### 5. 探针口径修正：Magpie 是全局 usage 文件

`~/.config/magpie/usage.jsonl` 同时记录 Codex、hiq 和其他 agent。
早先的探针把同期 Codex 的 217K 命中行算进了 hiq，造成「命中率突然
99.95%、tools 突然 79KB」的假象。`scripts/probe-cache-real.sh` 现在从
本次 `repo/.harness/timebus.ndjson` 提取唯一 `thr_…` id，只保留该
session 的 usage 行。

### 6. 实测与边界（必须按同一口径读）

14 请求多文件会话（本会话 id `thr_031484…`）：

```text
prefix 25.4K → 60.4K tokens
tools 96,883 B 全程字节不变；rewrite=0；CoT 回放 0
逐请求 95.5% → 99.66%（末条 in=205 / cached=60,416）
会话累计 91.32%（含 38.6K 首请求冷启动）
去掉首请求 96.58%
```

同期 Codex 自己在同一台 Magpie 上的长会话（4,810 请求）：

```text
累计 93.03%；最后 10 条 99.5 / 99.9 / 99.3 / 98.9 / 97.0 / 99.4 / 99.3 / 99.7 / 97.4 / 99.4
system 131KB + tools 80KB + 历史，前缀约 218K
```

结论没有变，但证据更硬：**99.5% 是「大前缀 + 小尾巴」的逐请求稳态，
不是含冷启动的会话平均。** 14 请求、60K 前缀、每轮 1K 工具结果，
算术上就是 98.4%；Codex 的 14 请求会话在这台机器上也只有 75.1%。
要把逐请求稳态推到 99.5，前缀要到约 200K；这条只能靠会话自然变长，
不能靠再裁剪工具结果（那会重新引入 retrieve 自噬）。

### 验收

```bash
cd /tmp/kh/codewhale
cargo test -q -p codewhale-skills
RUST_MIN_STACK=67108864 cargo test -q -p codewhale-engine --lib skills_catalog_is_recognized
RUST_MIN_STACK=67108864 cargo test -q -p codewhale-engine --lib workspace_change_starts_a_fresh_skills_catalog_listing

cd /Users/mac_522/Desktop/personal-Agentharness
KEEP_WS=1 HARNESSD_BIN="$PWD/target/debug/harnessd" \
HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
bash scripts/probe-cache-real.sh
```

补丁：`docs/patches/codewhale-cache-v8.patch`。

## 2026-11-24 06:xx V8.1：把 V8 的四处「只在真机成立」补成可回归

V8 的机制没问题，但全量测试暴露了四个「生产路径/测试路径不一致」的洞。
这一轮只修这些洞，不新增缓存机制。

### 1. 自动预热改成显式开关（默认关）

`crates/engine/src/core/engine/turn_loop/model_step.rs`。原来只要不是注入
client 就预热，wiremock 类测试因此每个 fixture 多发一次请求（17 个
「expected 1, got 2」）。现在要求 `HIQ_CACHE_PREWARM=on|1|true`；
`scripts/run-hiq.sh` 与 `scripts/bench-solve.sh` 默认打开，
`cargo test` 与 `smoke-app.sh` 保持关闭。依据：pi 的 cache warmer 是
显式策略（`apps/p2/docs/p2-notes.md:1713-1721`，`cacheWarming: idle|streaming|off`）。

读用量面板时注意：预热会**多出一行冷启动**。短会话里看到的是
「in=38,320 cached=0」+「in=48 cached=38,272」两行，第二行才是用户
真正等的那个请求（99.87%）。会话累计 49.94% 是这两行的平均，不是
逐请求命中率；关掉预热只会把第一行换成真实请求自己，命中率仍是 0%。

### 2. `retrieve_tool_result` 进了默认 active 列表

`crates/engine/src/core/engine/tool_catalog.rs` 的
`DEFAULT_ACTIVE_NATIVE_TOOLS` 增加该工具，并删掉 `should_default_defer_tool`
里的特判 —— 现在只有一个事实来源。原因不变：磁盘指针收据会点名这个
工具，若它按需激活，`tools` 段会在会话中途改写，从该字节起整段前缀失效
（Reasonix `benchmarks/tool-surface-cache`：只有尾部追加免费）。
Plan 模式仍不暴露它（没有可取的溢出结果）。

### 3. preview 与真实首请求体对齐

`preview.rs` 现在会：

- 用 `turn_loop::preparation::cache_identity_for` 写入同一个
  `prompt_cache_key`（不写 audit 快照，preview 不是请求）；
- 在会话还没有技能目录消息时，追加与
  `record_current_skills_catalog` 相同的 runtime 事件；
- turn_meta 的 `planned_compaction` 传 `None`，与生产
  `TurnMetadataSnapshot` 一致（生产在准备阶段也不带这条）。

对齐后 `preview::tests` 45 项全过，`/preview` 的 body hash 重新可信。

### 4. Runtime Chat 不再注入技能目录

`record_current_skills_catalog` 在 `runtime_chat_isolated` 下直接返回。
隔离聊天按契约没有 workspace/skills；之前会把「No skills are available」
塞进 provider-only 请求。

### 5. UA 断言改成 hiq

3 个上游测试还断言 `codewhale/`。按产品要求统一为
`hiq/<version>`（`client_user_agent`），测试改为 `starts_with("hiq/")`。

### 6. 全量测试结果（干净 HOME）

```text
7747 passed / 19 failed / 13 ignored
```

19 项全部与缓存机制无关，且单独跑均通过或属环境缺件：

- 并行满载下的超时（`lazy_boot`、`configured_goal_delay`、approval 等）：
  单独运行 3/3 通过；
- `pandoc` 未安装（2 项）；
- OS sandbox 的 `Native read grant ... unavailable`（6 项 dsh/mcp）；
- `fleet` / `dsh_terminal` 的时限类断言（满载时 10 vs 8）。

回归入口：

```bash
cd /tmp/kh/codewhale
RUST_MIN_STACK=67108864 cargo test -q -p codewhale-engine --lib preview::tests
RUST_MIN_STACK=67108864 cargo test -q -p codewhale-engine --lib \
  first_turn_waits_for_explicit_mcp_schema workspace_change_starts_a_fresh_skills_catalog_listing
```

补丁仍是 `docs/patches/codewhale-cache-v8.patch`（累计 diff，含 V8.1）。

---

## 2026-11-23 22:xx 缓存 V7：先把「99.5% 需要什么」算清，再谈优化

完整推导、实测表格、以及 Codex / Dim / Reasonix / pi 的逐文件对照，见
**`docs/CACHE-FIRST-PRINCIPLES.md`**。这里只留结论和本轮改动。

### 1. 公式和实测

```
命中率 = 1 − d / (P + d)
d = 本轮 assistant 消息 + 本轮工具结果 + 注入（当前为 0）
P = system + tools + 已稳定的历史
99.5% ⇔ P ≥ 199 × d
```

两份同引擎实测：

| 会话 | P | d（中位） | 命中 |
|---|---:|---:|---:|
| V6 探针，30 请求 | 26.7K→37.6K | 363 tok | 稳态 99.02% |
| 用户真实写代码会话，13 请求 | 31.6K→41.6K | 837 tok | 97.85% |

两边的 tools 都是 97,420 B 且 SHA 不变、CoT 回放 0。差的 800 vs 360 不是
harness 开销，是「写代码」这件事本身的输出。**41K 前缀下，即使工具结果全变成
0 字节，模型自身每轮 250–400 token 也把上限压在 99.1%。**

Reasonix 的 e2e 测试给出同样的结论（`cachehit_e2e_test.go:225`）：
「前缀完全稳定，短上下文也会停在 90% 以下」。它对 1K 窗口的验收线是
「后 10 轮中位数 ≥ 85%」。

### 2. 本轮落地的两件事

1. **逐请求归因工具** `scripts/cache-attribution.py`，移植 Reasonix
   `internal/runtime/agent/cache_shape.go` 的 `BodyChain` / `compareBody`：
   每个请求打印 `prefix / new / carried / rewrite / system / tools`，以及新增
   消息按 role 的 token 数。已接进 `scripts/probe-cache-real.sh` 末尾。
   它能在同一个输出里分开「前缀被改写」和「只是长了尾巴」。
2. **压缩触发点 80% → 90%**，照 Codex 默认
   （`codex-rs/core/src/session/context_window.rs` 的 `auto_compact_token_limit`；
   95% 可用窗口见 `models-manager/src/model_info.rs` 的
   `effective_context_window_percent`）。触发点取
   `min(窗口 × 百分比, 输入上限)`（`ContextBudget::compaction_trigger_for_percent`），
   所以 **256K/64K 路由上 80% 和 90% 都会被输入上限钳住，行为不变**；
   512K/1M 路由才多出 10% 的稳定前缀。真正决定 256K 桌面能否到 99.5 的是
   **输入上限本身**：约 184–192K。用户真实写代码会话的中位新增是 837 token，
   `184000/(184000+837)=99.55%`，`192000/(192000+837)=99.57%`。
   **长会话跑到上限就过 99.5；40K 的短会话到不了，这不是阈值问题。**

### 3. 需要产品决策的一项（没有默认打开）

要在 40K 上下文达到 99.5%，只能把工具结果降到接近「纯收据」：
Deva 的 DiskRef 约 110 字符（`docs/CACHE-RESEARCH-V4.md` §6），
Reasonix 的 `spillPays` 只在 `body − pointer ≥ pointer` 时才落盘
（`internal/runtime/agent/tool_output_spill.go`）。

代价是模型要多调一次 `retrieve_tool_result`，那一次本身又是一次 miss。
这是能力 vs 命中率的取舍，**不擅自改**。

### 4. 验收

```bash
python3 scripts/cache-attribution.py <抓包目录>          # 必须 PASS
python3 scripts/cache-attribution.py <抓包目录> --tail 10
```

要求：`rewrite=0`、`sys=-`、`tools=-` 全程成立；短会话看「稳态 ≥99.0%」，
长会话看 99.5%（按 §1 的 `P ≥ 199d`，d=500 时约 100K，d=363 时约 72K）。

### 5. 2026-11-24 00:xx 真机复测：前缀已无可归因的 miss

用 V7 引擎重跑两次真上游，抓包与工具审计都在：

1. **30 请求复测**（`/tmp/hiq-cache-real.pI6qof`，20:46，同一 `deepseek-v4.1-flash`）

   ```text
   tools=92,928B 固定；system 稳定；rewrite=0；replayed_reasoning_chars=0
   prefix 33.4K→37.6K；每轮新增 182–488 tok；本地算术命中 98.99%
   usage 合计 hit=946,048 / miss=40,825 = 95.86%（含 26K 冷启动）
   去掉首请求 ≈ 98.5%；末 10 轮 98.2%–99.4%
   ```

   逐请求拆开新增量，只有两类：`assistant(tool_calls)=88–359t` 与
   `tool=35–388t`。工具结果 1% 预算在 33K 前缀下约 1,320 字符，
   抓包里 `bash` 900–1,300 字符正是 head/tail + 恢复收据，没有漏压。

2. **41 请求长任务**（`/tmp/hiq-cache-real.cbymWd`，00:47–00:51，12 个文件逐个读）

   ```text
   prefix 25.4K→56.6K；末段 96.4%–98.9%
   合计 96.85%（含冷启动），去掉首请求 98.03%
   ```

   审计日志（`/tmp/hiq-tool-audit-long-*.ndjson`）显示：`read` 13,863 字符
   被 1% 预算压到 1,557，随后模型调用 `retrieve_tool_result` 取回 4,545；
   8,577 → 2,035，再取回 3,718。**这是裁剪→取回的自噬**，总新增比整段
   内联更大（4,545+1,557 > 13,863 的一半）。

   但按单请求命中率算，取回轮的 96–98% 仍高于把 13.8KB 整段塞进 50K 前缀
   （约 93.5%）。所以这轮**不改 1% 预算**：它确实提高了单请求命中，代价是
   多一次工具回合。要同时拿到「单请求 99.5%」和「不取回」，只能等前缀
   大到 100K 左右，或接受更小的工具视图（产品取舍，见 §3）。

3. **结论没有变化，但证据更硬**：V7 之后，前缀侧 `rewrite=0`、`system/tools`
   全程不动，miss 只剩模型自己的 `tool_calls` 和工具结果。30 请求会话在
   37K 前缀下稳态 98.5%–99.4%，41 请求会话到 56K 后末段仍被
   `retrieve_tool_result` 的大尾巴拉到 96–98%；把尾巴去掉（或前缀到
   100K）才会出现稳定 99.5%。

---

## 2026-11-23 20:xx 缓存 V6：工具面冻结 + 只保留 reasoning 字段在场

本轮目标仍是「稳态命中 99%」，且**只从 harness 出发**，不依赖换上游。用户给
了一个对照：dima（`arcships/dim`）日常平均 99.5% 以上。于是直接读 Dim 源码，
并在一台真实 DeepSeek 兼容上游上逐请求抓了 body + usage 做归因。

### 1. 先归因：真实会话的 miss 不是「尾巴」，是整段失效

从 `~/.config/magpie/usage.jsonl` 按 session 聚合，低命中会话长这样：

```text
09:11:32 in=  871 cached= 9216  tools=31559   normal
09:11:38 in=14229 cached=    0  tools=44186   ← tool_search 激活
09:11:44 in=  472 cached=13312  tools=44189
```

一次 deferred 激活把 `tools` 段从 **31,559** 字节加到 **44,186** 字节；工具块在
渲染后的 prompt 里位于 messages 之前，插入点之后的全部 token（也就是整段历史）
重新计费。那一个请求命中率 0%。同期 65%–76% 的会话基本都是这个形状。

依据：Reasonix `benchmarks/tool-surface-cache/README.md`（「The cost is the
position, not the change」）。

### 2. 机制一：会话级工具面冻结（`HIQ_TOOL_SURFACE=frozen`）

Dim 的做法是分支启动时采用当时的 registry 工具集，整个 Session 字节不变
（`dim-agent-capabilities/src/tool_binding.rs:5-8`）。照抄：

`core/engine/tool_catalog.rs::ToolSurfacePolicy::new_with_surface_freeze` 在
catalog 定稿后把每个工具的 `defer_loading` 清成 `false`——它们全部进入 eager
段（catalog 顺序），`active_names` 自然是全集；之后 `tool_search`、激活缓存、
淘汰都不会再重排工具块。

- 默认值仍保留上游的 deferred 语义（否则一大批上游单测失去意义）；
- hiq 的启动器 `scripts/run-hiq.sh` 显式传 `HIQ_TOOL_SURFACE=frozen`，
- 想回到旧行为：`HIQ_TOOL_SURFACE=deferred`。

真上游实测（`scripts/probe-cache-real.sh`，62 个工具 / 96,883 字节）：

```text
req#1..req#7 tools 全是 96,883B  ← 整场不变
```

代价是首请求变大（约 24k token 的工具块）。缓存命中价约为原价 10%，所以
「一次 97 KB 的稳定块」比「31 KB 但要改两次」更便宜；Dim 和 Codex 都是大
工具面前提。

### 3. 机制二：DeepSeek 兼容中转只保留字段「在场」

在真实中转上做了 4×3 组对照（`deepseek-v4.1-flash`，effort low/high/max）：

| 工具轮里的 `reasoning_content` | 结果 |
|---|---|
| 字段缺失 | 200，但 **`cached=0`**（整段前缀 miss） |
| `""` | 200，`cached=256`（命中） |
| 空格 / placeholder / 真实 CoT | 200，`cached=256`（命中，但白付 token） |

结论：字段必须在场，内容不必。上几轮把整段思维链回放，等于每轮都把
上一轮的 thinking 再买一遍。

落点：`client/chat.rs::presence_only_reasoning_route`。规则只对
**`ProviderKind::Custom` + DeepSeek 模型 id** 生效（也就是 Magpie / cc-switch
这类 openai-compatible 中转）；一手 `api.deepseek.com` 保持旧的 placeholder
路径，因为空串在官方 thinking 模式下的行为没有实测过，400 比多几十个 token
更糟。`HIQ_REASONING_REPLAY=full` 可整体回退。

同时把 sanitizer 从「仅流式」改成两条路径都跑：预热请求是
`max_tokens=1` 的非流式调用，如果它和真实请求的 body 不一致，预热写进去的
前缀下一轮根本对不上。

### 4. 机制三：UA 改成 `hiq/<version>`

引擎默认 UA 是 `Mozilla/5.0 (compatible; codewhale/...)`，中转的用量日志把
它归成 `Mozilla`。改成 `hiq/0.10.3`（`client.rs::client_user_agent` 与
`fetch_models` 两处）。`hiq-proxy` 仍是 `hiq/$VERSION`。

### 5. 真上游实测结果

`scripts/probe-cache-real.sh`（本机 Magpie → `deepseek-v4.1-flash`，7 个请求）：

```text
tools=96,883B 整场不变；replayed_reasoning_chars=0（每一条）

19:55:38 in=26556 cached=   384   1.43%   ← 首请求（预热）冷启动
19:55:42 in=   60 cached=26880  99.78%
19:55:44 in=  567 cached=26880  97.93%
19:55:47 in=  506 cached=27392  98.19%
19:55:49 in=  684 cached=27776  97.60%
19:55:52 in=  515 cached=28416  98.22%
19:55:55 in=  471 cached=28928  98.40%

会话累计 85.02%；去掉首请求 98.34%
```

对照修前同规模会话：中间一旦激活工具就是 0%，整体 65%–87%。

### 6. 必须说清的上限（和 99.5% 的距离）

命中率 = 1 − 新增 token / 总 token。本轮把「新增」压到了真实内容本身
（模型自己的 tool_use + 工具结果），**没有可再白拿的部分**：

```text
29k 前缀 + 每轮 500 → 98.3%
100k 前缀 + 每轮 500 → 99.5%
200k 前缀 + 每轮 500 → 99.75%
```

本轮探针的会话只有 7 个请求、上下文 29k，所以自然停在 98.3%。引擎的自动
压缩阈值是路由窗口的 ~85%（256k → ~217k），真实长会话会一路涨到十几万
token，那时同样的每轮 500 就是 99.5%+。Dim 的 99.6% 也是这个形状：大而稳定
的前缀 + 很小的增量。

所以：**短会话不可能平均 99%；长会话的稳态可以。** 这不是实现偷懒，是
算术。谁能把「每轮 500」再压下去而不丢信息，谁就再上一个台阶。

### 7. 验收

```bash
cd /tmp/kh/codewhale
cargo test -q -p codewhale-engine --lib frozen_surface_advertises
cargo test -q -p codewhale-engine --lib unfrozen_surface_keeps
cargo test -q -p codewhale-engine --lib presence_only_relay
cargo test -q -p codewhale-engine --lib official_deepseek_route_keeps
cargo test -q -p codewhale-engine --lib sanitize_thinking
cargo test -q -p codewhale-engine --lib reasoning_replay

cd /Users/mac_522/Desktop/personal-Agentharness
HARNESSD_BIN="$PWD/target/debug/harnessd" \
HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
bash scripts/probe-cache-real.sh          # 真上游；要求工具面不变、零 CoT 回放

HIQ_TOOL_SURFACE=frozen ... bash scripts/probe-tool-surface.sh   # 冻结=字节相等
...                          bash scripts/probe-tool-surface.sh   # deferred=只追加
```

补丁快照：`docs/patches/codewhale-cache-v6.patch`（v5 及更早保留）。

---

## 2026-11-23 10:xx 缓存 V5.1：取回直通 + 工具面按激活顺序追加

V5 的探针暴露了两个真问题，V5.1 都落到了引擎里，并各有一个回归探针。

### 1. `retrieve_tool_result` 的自噬

V5 把工具结果压到 1% 预算后，模型取回 8,301 字符的 summary，又被同一条
批量预算压成 91 字符收据，并保存成**新 artifact**。模型只能继续追新 ref：
一次回合里连取 5 次，artifact 从 1 个涨到 3 个，命中率反而更差。

修法（`core/engine/context.rs::ToolResultBatchBudget::view`）：取回工具是
「展开」原语，跳过**批量**的第二次截断；它自己的 schema 已经限界
（`max_bytes` 默认 8 KiB、硬上限 128 KiB），而逐结果投影仍会施加窗口 3%
的 inline 上限。这与项目里已有的 `read_budget_bytes` / `evidence_available`
直通规则是同一条：**已经自限界的输出不再二次截断**。

实测（`scripts/probe-tool-budget.sh`）：

```text
修复前：7 步，artifact 3 个，retrieve 8301→91，随后 178/493/179/242 继续追
修复后：4 步，artifact 1 个，retrieve 8301→8301（模型真正看到内容）
```

那一步的命中率会掉到 ~80%：8.3k 字符≈2.1k token，是模型主动读入的新内容，
不是可优化掉的尾巴。读得少、但读不到，等于没读。

### 2. deferred 工具激活会中间插入

`active_tool_list_from_catalog` 早已把「先 eager、后 activated」分两段，但
尾段内部仍按目录名排序：先激活 `Web`、再激活 `Git` 时，`Git` 会插到 `Web`
前面，`Web` 之后的字节全部作废。

修法（`core/session.rs::ToolActivationCache.order` +
`tool_catalog.rs::active_tools_for_request_ordered`）：缓存新增一份
**首次激活顺序**，`record_use` 的 LRU 重排不碰它；出站 `tools` 的尾段按它
追加。会话恢复时没有 admission 记录的 deferred 工具仍按目录序兜底。

依据：Reasonix `benchmarks/tool-surface-cache/README.md` 实测
「The cost is the position, not the change」——尾部追加时已有前缀全命中；
Octet `CACHE_AUDIT.md` 也要求 advertised ordering 必须确定。

真引擎探针（`scripts/probe-tool-surface.sh`，本地 mock 上游脚本化两次
`tool_search`）：

```text
激活前 : [... 18 个 eager ..., tool_search]
+Web   : [... 18 个 eager ..., tool_search, Web]
+Git   : [... 18 个 eager ..., tool_search, Web, Git]
PASS deferred 激活只追加 tools 尾部；前一次工具面保持字节前缀
```

### 3. 必须说清的上限：128-token 块 + 短会话

真实 usage 里 `cached` 是 128 的倍数（9600/9728/9856…），每次请求至少重付
最后一块。9.7k 前缀下算术上限就是 **98.7%**；要到 99% 需要前缀 ≳ 13k，
30k 以上才稳。短会话（2–4 个请求）还有首轮冷启动，99% 不可能。

V5.1 做的是把「可避免的损失」压到只剩块粒度；剩下的要靠会话变长、
前缀变大（历史自然增长），不是靠再发明一个开关。

### 验收

```bash
cd /tmp/kh/codewhale
cargo build -p codewhale-cli --bin codewhale
cargo test -p codewhale-engine --lib activated_deferred_tools_append
cargo test -p codewhale-engine --lib activation_order_keeps
cargo test -p codewhale-engine --lib core::engine::tool_catalog::
cargo test -p codewhale-engine --lib core::session::tests::

cd /Users/mac_522/Desktop/personal-Agentharness
HARNESSD_THREAD_BODY='{"auto_approve":true,"model":"deepseek-v4.1-flash"}' \
CODEWHALE_HOME=/tmp/cw-budget-$(date +%H%M%S) \
HARNESSD_BIN="$PWD/target/debug/harnessd" \
HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
CODEWHALE_BASE_URL=http://127.0.0.1:57113 \
bash scripts/probe-tool-budget.sh

HARNESSD_THREAD_BODY='{"auto_approve":true,"model":"deepseek-v4.1-flash"}' \
CODEWHALE_HOME=/tmp/cw-toolsurface-$(date +%H%M%S) \
HARNESSD_BIN="$PWD/target/debug/harnessd" \
HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale \
bash scripts/probe-tool-surface.sh
```

---

## 2026-11-23 09:xx 缓存 V5：工具结果单轮聚合预算

用户目标不变：不绑定 Magpie / cc-switch，只从 harness 出发把**稳态**命中做到
99% 以上。V4 把「新增量」定位成最后一根杠杆；V5 把它做掉，并从真引擎里
量到了效果和一个更大的隐患。

### 机制（全部落在引擎，不依赖上游）

| 关注点 | 文件 | 做法 |
|---|---|---|
| 单轮聚合预算 | `core/engine/context.rs`、`turn_loop.rs` | 同一个 model step 的所有工具结果共享 `min(窗口 3%, 上次请求 input 的 1%)` 字符预算；按调用顺序用 `remaining / results_left` 分配，前面的小结果把余量留给后面 |
| 三段式降级 | `tools/truncate.rs` | 超预算先 `preserve_full_output_for_model_context` 落 artifact，再 `fit_to_inline_budget` 生成 head/tail + `retrieve_tool_result ref="art_…"` 收据；UI 仍保留全文 |
| 收据下限 | `context.rs` | 320 字符（单条）/ 128×n（一批），只保证「Deva 型 DiskRef 收据装得下」；草案的 2k 下限在 12k 前缀下≈500 token=4%，命中上限只有 96%，与 99% 目标矛盾，故下调 |
| 归因 | `turn_loop.rs` | 每个 tool batch 写 `tool.budget`（prefix/window/results/budget_chars），每条结果写 `tool.context`（output_chars/context_chars）到 `CODEWHALE_TOOL_AUDIT_LOG` |
| 取回工具常驻 | `core/engine/tool_catalog.rs` | `retrieve_tool_result` 不再 deferred：收据指向它，若还要先 `tool_search`，等于两次改写 tools 段、两次整段前缀失效 |

来源：Reasonix `internal/runtime/agent/agent.go:43` `MaxToolOutputBytes`（先落全量
再做 head/tail 投影）；Deva 实测 `DiskRef` 文案（全量→摘要→磁盘引用，
~110 字符收据）；预算公式与算术见 `docs/CACHE-RESEARCH-V4.md` §2/§6。

环境开关：`HIQ_TOOL_BUDGET=off` 关闭聚合上限；数字值把上限钉成字符数（基准用）。

### 真引擎实测（`scripts/probe-tool-budget.sh`，60KB 首行 / 32,514 字符输出）

```text
tool.budget : prefix=9,776  window=1,000,000  results=1  budget=391
tool.context: bash              32,514 → 91   (artifact)
              retrieve_tool_result   179 → 179
              retrieve_tool_result   282 → 282
回合命中率  : 98% 96% 96% 96% / 98%（~10k 前缀，算术上限就在 96–98%）
```

- 32,514 字符的工具结果只让下一请求增加 ~90 字符 + 模型自己的 tool_use；
  没有聚合预算时这里是 3% 窗口（100k 字符）；
- 模型**直接**调用 `retrieve_tool_result`，没有 `tool_search` 中转，
  tools 段全程不变；
- 1 个新 artifact 持有全文，`retrieve_tool_result` 可回读；
- 10k 前缀下 96–98% 是算术边界：每步模型自己输出的 tool_use/推理约
  200–300 token。前缀到 50k 后同一新增量就是 99%+。

### 这轮暴露的下一根杠杆（已在 V5.1 解决）

**deferred 工具激活会整段作废缓存。** 09:11 那次探针里模型先 `tool_search`
再取回，tools 段增长 ~3.7k token，那一请求从 99% 掉到 96%。V5 把
`retrieve_tool_result` 常驻解决了这条路径；其余工具（Git/Run/Web/apply_patch…）
仍是「首次使用时改写 tools 段」。下一步应做**会话级工具面冻结**：
首请求就固定一组常用工具，或把激活改成不改变 tools 字节的旁路。

### 验收

```bash
cd /tmp/kh/codewhale && cargo test -p codewhale-engine --lib tool_batch_budget
cargo test -p codewhale-engine --lib one_model_step_spends
cargo test -p codewhale-engine --lib aggregate_budget_outranks
cargo test -p codewhale-engine --lib non_yolo_mode_retains_default_defer_policy

cd /Users/mac_522/Desktop/personal-Agentharness
CODEWHALE_HOME=/tmp/cw-budget HARNESSD_BIN=... HARNESS_ENGINE_BIN=... \
CODEWHALE_BASE_URL=http://127.0.0.1:57113 \
HARNESSD_THREAD_BODY='{"auto_approve":true,"model":"deepseek-v4.1-flash"}' \
bash scripts/probe-tool-budget.sh
```

> 探针要显式给一个上游确实服务的模型名；不写 thread body 时引擎默认
> 可能解析成 `deepseek-flash`，而部分 Magpie 副本现在会拒绝该名字。

补丁：`docs/patches/codewhale-cache-v5.patch`。

---

## 2026-11-23 06:xx 缓存 V4：本地前缀稳定，但上游只回 G+T

用户要求：不绑定 Magpie / cc-switch，只从 harness 出发把稳态命中做到 99%。
本轮先做归因，结论来自 **57 条真实请求**（`~/.hiq/orbit-events.ndjson`）：

- `prefix_check` 57/57 `stable`，tool schema SHA 全程 `8dd7b727…` 不变；
- 但命中只在 `8192`（G+T 的 token 数）和 `~50k`（整段）之间跳；
- 同一会话隔 5–20 秒就从 33,536 掉回 8,192 —— 本地前缀没动，
  只能是请求落到了没有这份历史的缓存副本 / relay 只保留静态段。

干净探针仍是 **99.02%**（`/tmp/cw-real6y`，10 轮，91,648/92,560）。
所以 99% 的公式是 `1 − Σ新增/Σ前缀`：前缀要稳、要大，新增要小；
短会话的首轮任务正文无法变成 hit。

### 本轮引擎改动（3 处）

1. **Custom provider 吃 `CODEWHALE_BASE_URL`**
   `crates/config/src/config_resolve.rs`
   —— engine 进程里一直有 `CODEWHALE_BASE_URL=http://127.0.0.1:57113`，
   但 Custom 只读 `[providers.<name>]`，所以 hiq-proxy `requests` 恒为 0、
   UA 仍是 `Mozilla`。现在代理真正在链路里，UA 是 `hiq/0.1.0`。
2. **所有 OpenAI 兼容路由发 `session_id` / `session-id` 头**
   `crates/engine/src/client/chat.rs`
   —— 来源 Galley issue 08（订阅后端 0/6→6/6）与 Codex CLI；
   与 body `prompt_cache_key`、`x-session-affinity` 三件套同源。
3. **四层缓存归因**
   `client/chat.rs` + `core/session.rs` + `turn_loop/preparation.rs`
   —— 每次请求记录 static/tools/session/history 四组 hash；变化时写
   `target="prefix_cache"` 日志并指明层。全相等但仍 miss = 上游问题，
   不再靠猜。来源 Reasonix `cache_shape.go` / Tianshu `cache-diagnostic.ts`。

详细证据、算术和下一根杠杆（工具结果单轮聚合预算）见
`docs/CACHE-RESEARCH-V4.md`；补丁清单见 `docs/ENGINE-PATCH.md` 的 V4 段。

### 实测（2026-11-23 05:39–05:53，桌面引擎走 hiq-proxy）

同一个新线程连跑 10 轮（`thr_0b6a0e86…`，deepseek-v4.1-flash）：

```text
87.8%  99.2%  98.5%  99.6%  99.4%  99.4%
99.1%  98.9%  98.7%  99.7%  99.5%  99.3%
合计 120,192 / 122,320 = 98.26%（含首轮）；剔除首轮 = 99.2%
```

- `hiq-proxy /__hiq/health.requests` 从 7 涨到 19，UA = `hiq/0.1.0`；
- `~/.hiq/engine.log` 中 `cache audit` / `prefix re-pinned` /
  `undeclared prefix` 全部 0 条 —— 本地前缀 10 轮没有动；
- 首个请求已经命中 8,832 token，说明新线程复用了别的会话写下的 G+T；
- 剩余差距全部来自首轮任务正文（1,231 token），这是算术边界，
  不是 prefix 退化。

随后在同一线程跑两轮真实工具调用（读文件 + `echo hi`）：

```text
98.8%  98.8%  95.3%  0.0%  98.7%  96.8%
会话累计 173,568 / 188,287 = 92.18%
```

那条 `0.0% / in 11,311` 是工具结果轮，`cache audit` 仍然 0 条 ——
本地字节没变，请求在 tools 之后整段没命中，属于上游副本/命名空间切换。
它一条就把 18 请求的会话从 ~98% 拉到 92%。这就是为什么：
**短会话的单次路由 miss 无法用 prompt 写法抹平；只能靠更长的前缀摊薄，
或让网关真正按 `session_id` 粘住。**

### 待办

- ~~用新二进制跑真实 6–10 轮~~（已完成，见上）。
- ~~工具结果预算~~（V5 已完成，见上）：`min(窗口 3%, 当前前缀 1%)`
  + 单轮聚合上限，超出按调用顺序降 DiskRef。
- ~~组合补丁~~（V5 已重新生成 `docs/patches/codewhale-cache-v5.patch`）。
- 下一根杠杆：会话级工具面冻结，消掉 deferred 激活造成的 tools 段改写。

---

## 2026-11-23 02:xx 缓存 V3：预热改为原样重放

上一版 warm 会丢掉当前 user turn、追加 `请只回复 OK`，只能保住 G/T/S/H。
对贴日志/贴文件的长首轮，任务正文仍然全 miss。V3 改成 A 级项目的重放契约：

- Octet `crates/octet-agent/src/cache_warmer.rs`：
  `request.clone()`，只改 `max_output_tokens=1`，注释明确
  "No synthetic user suffix, assistant cache boundary, tool choice, or
  thinking change"；
- pi `packages/coding-agent/src/core/cache-warmer.ts`：request
  "exactly as it was sent"，TTL 90% 刷新；
- 本项目 Chat wire：`build_cache_warmup_request_for_wire(request, true)`
  直接 clone + `max_tokens=1`；非 Chat 保持旧行为，避免 Anthropic
  thinking budget 被改。

同时补上：

- `Session.cache_warm_ok`：失败不再当成“24h 内已 warm”，60s 退避后重试；
- warm 本地账本 key 带 provider + base_url：换路由必须重新 warm；
- `scripts/prefix-audit.py` 按 `max_tokens==1` 识别 warm，并断言 warm 的
  messages 与真实首轮**完全相等**；
- 调研细节与稳态 99% 的算术上限：`docs/CACHE-RESEARCH-V3.md`。

注意：用户已明确**不要绑定 Magpie**。`x-session-affinity` 只是可选的路由
提示，核心仍是引擎自己的 prefix key + 原样重放；换 cc-switch 或其他网关
不应改变 harness 行为。

---

## 2026-11-22 22:xx 缓存架构定稿：G/S/H/T，affinity 降为次要隔离

> 这一节比下面的 19:3x 更新。19:3x 的 affinity 修复仍然有效，但**不是**
> 99% 命中率的解法。

### 实测事实

Codewhale 0.10.3、deepseek-v4.1-flash、两个不同 workspace，抓包：

| 请求 | system | tools | 整包 |
|---|---:|---:|---:|
| T1 首轮 | 4,579 B | 26,569 B | 32,619 B |
| T2 首轮 | 4,579 B | 26,569 B | 32,620 B |

- 两个 workspace 的 `system` / `tools` **逐字节相同**；
- 唯一漂移是首条 user 里的 `Current workspace: ...`；
- system 末尾仍有 `## Environment` + `<!-- cw:ctx:route -->`（约 126 B）。

DeepSeek 的渲染顺序是 **system → tools → messages**。system 末尾这 126 B 一变，
后面 26.5 KB 工具目录全部作废。这就是“新线程首轮只有 16%”的结构性原因。

生产基线（`~/.config/magpie/usage.jsonl`，233 请求 / 22 会话）：

- 总命中 55.70%；
- 新 per-thread 会话稳态 98.3–98.4%；
- 每个会话首轮占 8.0% token，命中 16.01%。

### 定稿方案

`docs/CACHE-ARCHITECTURE.md`：

```text
G global system   宪法 + core execution          跨项目、跨会话字节一致
T tools           基础工具目录，稳定排序          不随会话变化
S session prefix  environment/route/memory/goal   system 之后、history 之前
H history         只追加                         不改写
D dynamic tail    turn_meta/context_update       只动尾部
```

落地：在 Codewhale wire 层把 system 按全局/会话切开，会话块作为第一条 user
消息放在 tools 之后。补丁与回滚开关见 `docs/patches/` 和架构文档 §5。

### 调研

全量 689 Stars → 468 关键词候选 → 20 精读，矩阵在
`docs/research/CACHE-RESEARCH-MATRIX.md`。直接采用 Reasonix / DeepSeek Harness /
OpenHuman / Pi / Tianshu / Waveloom 的已验证机制。

---

## 2026-11-22 19:3x 收尾：按会话隔离 affinity（已被上一节取代）

> affinity 现在只作为会话级隔离的兜底，不是核心方案。

### 结论

- 缓存命中率低的主因不是压缩或 usage 统计，而是**所有 hiq 线程共用一个
  常量 `x-session-affinity: hiq`**，Magpie 把不同会话当成同一个会话，旧线程
  的粘性还会污染新线程。
- 现在由 Codewhale 引擎按 **Runtime thread id** 注入 `x-session-affinity`；
  `hiq-proxy` 只在入站没有该头时兜底，绝不覆盖。
- 真实链路实测：两个线程首条 prompt 完全相同，Magpie 记录到不同的 `session`；
  同一线程第二轮 `cache_read` 从 0 升到 8064。

### 本轮改动

1. **引擎最小补丁（D4 唯一例外，用户已要求优先采用验证过的最佳方案）**
   - 文件：`docs/patches/codewhale-session-affinity.patch`
   - 说明：`docs/ENGINE-PATCH.md`
   - 注入点：
     - `runtime_threads/manager.rs::start_turn_with_narrowing_for_caller()`
       —— 关键，`route.preflight_async()` 会从 `cfg_snapshot` 重建 client；
     - `runtime_threads/manager.rs::resolved_route_for_thread()`
       —— compaction / 旁路；
     - `core/engine.rs::current_runtime_route()` 与
       `new_admitted_with_subagent_manager()`。
   - 来源：OpenCode `packages/opencode/src/session/llm/request.ts` 的
     `x-session-affinity: <sessionID>`；不是自发明。
   - 除这些注入点外仍遵守 D4：不链接引擎 crate、不 vendored。
2. **`hiq-proxy` 的 session affinity 派生**
   - 优先显式 `prompt_cache_key` / `session_id` / `thread_id` / metadata；
   - 否则用 `model + 首条 user 消息` 哈希；
   - 入站已有 `x-session-affinity` 时绝不覆盖。
3. **Responses API 归一化**
   - `input` 字符串与 `input_text` 数组统一走 `input_item_text()`，避免派生
     affinity 时把两种请求形状算成不同前缀。
4. **并行测试隔离**
   - `sidepane_full_width_tests` 的两个用例现在显式 `layout_restored = true`。
     布局 store 是进程级全局的，首帧会恢复「上一次测试写进去的布局」，把
     用例刚设的 400px 覆盖成 900px。
   - `update_parent_lock_serializes_helpers` 改为在释放锁后**重新 open**，
     并在 1s 内重试。并行测试 fork helper 的窗口可能短暂继承锁 fd，旧用例
     复用「持锁期间打开的 fd」会偶发失败。

### 验收证据

| 命令 / 探针 | 结果 |
|---|---|
| `cargo test -q -p hiq-proxy` | **14 + 9 passed / 0 failed** |
| `python3 docs/patches/verify-session-affinity.py --engine /tmp/kh/codewhale/target/debug/codewhale` | **PASS**：T1 两轮 `thr_832e…`，T2 `thr_6932…`，同 prompt 不串会话 |
| `bash scripts/self-update.sh` | **PASS（7 步）**：`PASS self-update：测试、打包、真引擎 smoke 全过，已替换桌面版。` |
| `cargo test -p harnessd`（脚本内） | **134 passed / 0 failed** |
| `cargo test -p orbit-pi --bin orbit-pi`（脚本内） | **1936 passed / 0 failed / 9 ignored**（独立复跑 33s / 40s 均过） |
| 真引擎 smoke | **PASS**：回合闭合、工具调用、多会话、`/sop`、目标模式、L4 记忆、L7 插件链 |
| 第 6 步 affinity | **PASS**：`T1=thr_834f…`、`T2=thr_31c8…`、`T1-second=thr_834f…` |
| `hiq-proxy /__hiq/health` | `user_agent: hiq/0.1.0`，`requests: 3` |
| 安装版 | `0.2.21`，`~/Applications/hiq.app` 已替换并后台重启 |

**生产链路实测（2026-11-22 19:44，Magpie `usage.jsonl`，0.2.21 新进程）**：

```text
T1 thr_320999b8b738458c8ec43916c03ac2fa  cache_read=0     in=8077
T2 thr_3c5818f785a1416d97c67eb7da15a955  cache_read=0     in=8077
T1 thr_320999b8b738458c8ec43916c03ac2fa  cache_read=8064  in=115
```

19:34 用 0.2.20 进程复测过一组同样结果：
`thr_ccdf…` / `thr_5c3a…` / `thr_ccdf…`（8064/8077）。
两个线程首条 prompt 相同但 `session` 不同；同线程 `served` 稳定为
`opencode-go/deepseek-v4.1-flash`，第二轮命中 8064/8077（≈99.8%）。

### 说明

- `POST /v1/threads` 本轮再次实测 **HTTP 201**；自举 smoke 也走同一条
  引擎/harnessd 链路通过。用户截图里的旧报错不再复现。
- Magpie 面板的 `Mozilla` 是引擎硬编码 UA，但生产请求经 `hiq-proxy` 后
  UA 已改写为 `hiq/0.1.0`；上面 `agent=="hiq"` 的 usage 行就是证据。
- 未做物理键盘/CUA 注入验证；窗口与后台进程已启动，真实回合由
  `smoke-app.sh` 覆盖。

---

## 2026-11-22 11:4x 收尾（历史）

### 已上线

| 项 | 状态 |
|---|---|
| 安装版 | `~/Applications/hiq.app` 已原子替换为 **`0.2.20`**（2026-11-22 11:40），旧版在 `hiq.app.bak`；GUI、harnessd、引擎、hiq-proxy 均在运行 |
| 身份标识 | 出站模型请求仍走 `hiq-proxy`，`User-Agent: hiq/0.1.0`；不是 curl，也不是 Mozilla。判据是 `http://127.0.0.1:<proxy>/__hiq/health` |
| `POST /v1/threads` | 用户截图时间为 **2026-11-21 13:48**，早于当前安装版；当前直连 `http://127.0.0.1:34567/v1/threads` 实测 **HTTP 201**，返回 `thr_82a0…` |
| 默认权限 | `~/.orbit-pi/access.json` 为 `{"mode":"full-access"}` |
| 自举更新 | `bash scripts/self-update.sh` 现在是 6 步门禁：harnessd 测试 → orbit-pi 全量测试 → release 构建 → 打包 → 真引擎 smoke → 原子替换并重启；全部通过才安装 |

### 本轮修复

1. **并行测试互相污染**
   - `backdrop_layout_tests.rs` 原先统计整个 App 的通知，完整套件并行时会收到
     无关会话/文件事件。
   - 改为直接测 `advance_backdrop()` 的确定性契约：同一帧返回 `false`，跨帧返回 `true`；
     `events.rs` 的 `advance_backdrop` 提升为 `pub(super)` 供测试调用。
2. **自举门禁缺 orbit-pi**
   - `scripts/self-update.sh` 在打包前新增
     `cargo test -p orbit-pi --bin orbit-pi`，防止桌面层回归只有手工测试才发现。
3. **版本落盘**
   - `apps/orbit/crates/orbit-pi/Cargo.toml` / `apps/orbit/Cargo.lock` 升至 `0.2.20`。

### 验收证据

| 命令 / 探针 | 结果 |
|---|---|
| `bash scripts/self-update.sh` | **PASS**：`PASS self-update：测试、打包、真引擎 smoke 全过，已替换桌面版。` |
| `cargo test -p harnessd`（脚本内） | **134 passed / 0 failed** |
| `cargo test -p orbit-pi --bin orbit-pi`（脚本内） | **1936 passed / 0 failed / 9 ignored** |
| 真引擎 smoke | **PASS**：回合闭合、工具调用、会话落盘；多会话切换/侧栏 2 条；`/sop` 2/2；目标模式自动续跑并以 `GOAL_COMPLETE` 收尾；L4 记忆召回；L7 插件链生效 |
| `defaults read ~/Applications/hiq.app/Contents/Info CFBundleShortVersionString` | `0.2.20` |
| `curl http://127.0.0.1:34567/healthz` | `{"status":"ok","protocol":"v2","service":"deepseek-app-server"}` |
| `hiq-proxy /__hiq/health` | `ok:true`，`user_agent: hiq/0.1.0` |
| 进程检查 | `Applications/hiq.app/Contents/MacOS/orbit-pi` + `harnessd serve --compat orbit` 均存活 |
| 直接建线程 | **HTTP 201**，`permission_posture:"full_access"`，`auto_approve:true` |

### 说明

- 截图里的 `Prompt失败：POST /v1/threads` 不是 0.2.20 的当前复现；该截图早于
  0.2.19（23:57）和 0.2.20（11:40）的两次安装。此前的看护重启、完整错误链、
  SSE 游标续传仍保留。
- 本次安装只做稳定性和门禁收口，没有改 UI 交互形状；UI 主线仍是 Orbit/GPUI 二开，
  不做纯 Rust 桌面重写。

---

## 2026-11-21 23:4x 收尾（历史）

### 已上线

| 项 | 状态 |
|---|---|
| 安装版 | `~/Applications/hiq.app` 已原子替换为 `0.2.19`（2026-11-21 23:57），旧版在 `hiq.app.bak`；当前窗口、引擎、harnessd 均在运行 |
| 身份标识 | 出站模型请求经 `hiq-proxy`，`User-Agent: hiq/0.1.0`。不是 curl，也不是 Mozilla；判据是 `http://<proxy>/__hiq/health`（注意不是 `/healthz`） |
| `POST /v1/threads` | 旧报错的真实原因是**引擎端口无人监听**，不是建线程逻辑失败。看护现在会重启引擎，界面无需重启即可继续发消息 |
| SSE 跨引擎重启 | 已按引擎的持久日志游标续传，`Last-Event-ID` + `seq` 去重；切回旧会话从 `latest_seq` 开始，不重放整段历史 |
| 回合终态 | 只认**当前 `active_turn`** 的 `turn.completed` / `turn.failed`；旧回合重放的终态不会提前结束新回合的 drain |
| 自举更新 | `bash scripts/self-update.sh` 已完整跑通：134 条 `harnessd` 测试、release 打包、真引擎 smoke、UA / 多会话 / `/sop` / 目标模式 / L4 全 PASS 后才替换 app |

### 本轮根因与修法

1. **跨引擎重启后第二轮没有助手回复**
   - 新订阅会重放上一轮日志；`drain_async_events` 把上一轮的
     `turn.completed` 当成当前回合终态，提前收工。
   - `Frame` / `UiEvent` 增加可选 `turn_id`；`SessionState.active_turn`
     由 Prompt 回包或 `turn/started` 记录；`main.rs::is_terminal_for()`
     要求终态的 turn 与 active turn 相同。
   - SSE 订阅带 `Last-Event-ID`，按 `seq` 去重并过滤不属于当前回合的重放事件。
   - `thread/start` 清空游标；`thread/resume` / `thread/fork` 从
     `GET /v1/threads/{id}.latest_seq` 开始。
   - 回归覆盖：旧终态不结束新 drain、重连带游标、旧 delta/终态被过滤、
     新 delta 只投一次、resume 从日志尾部开始。

2. **`POST /v1/threads` 错误不可读 / 引擎死后不恢复**
   - HTTP 连接被拒现在带完整 URL 和底层错误；只对“连接未送达”重试 2 次，
     超时不重试，避免重复执行回合。
   - `scripts/run-hiq.sh` 启动后校验 34567 的监听 PID 必须就是新引擎，
     防止 macOS `SO_REUSEPORT` 把请求分给旧进程。
   - 看护不再“连续失败 4 次就永久放弃”：稳定 60s 清零；失败按
     1/2/4/8/15s 退避；进程存活但 `/healthz` 连续 3 次不通则杀掉重启。
   - 全量脚本已过 `bash -n`；Go 插件已过 `go vet ./... && go build ./...`。

### 验收证据

| 命令 / 探针 | 结果 |
|---|---|
| `cargo test -p harnessd` | **134 passed**（113 lib + 5 main + 16 integration） |
| 真引擎跨重启探针 | **PASS**：同一线程先发 `PRE-RESTART`，杀引擎并重启，再发 `AFTER-RESTART`；两次 `turn.end`，流式文本没有重复 |
| `scripts/self-update.sh` | **PASS**：测试、打包、真引擎 smoke、安装、后台重启全过 |
| `bash -n scripts/*.sh scripts/lib/*.sh` | **PASS** |
| `hiq-proxy /__hiq/health` | `user_agent: hiq/0.1.0` |
| 目标模式真回合 | **PASS**：`/goal` 写入 active → 自动续跑 1 回合 → 模型输出 `GOAL_COMPLETE` → 持久状态变 `complete`（`HIQ_SELFTEST_GOAL=1`，只跑临时工作区） |

### 窗口验收边界

- 首次启动出现过「hiq.app 想访问“桌面”文件夹」的 TCC 权限框；重启后已不再
  覆盖窗口。若换机器/重装后再次出现，点一次「允许」即可，这是系统隐私授权。
- 安装版窗口截图（2026-11-21 23:59）经 OCR 读到 `hiq` / `新建任务` / 项目 /
  会话 / `描述任务…` / `已连接`；composer 内有可见输入光标。
- GPUI 没有向 CUA 暴露可用的 AX 树，`getApp` 会超时，因此不能靠 CUA 做物理
  键盘注入。焦点实现是窗口创建时 `window.focus`、下一帧补焦、窗口重新激活时
  把键盘还给 composer；同一 `PiClient` 的真实回合由 `smoke-app.sh` 覆盖。
- 目标模式的后端、自动续跑、真实模型回合和 chip 投影已有测试；在窗口里可直接
  输入 `/goal status` 和 `/goal <目标>` 查看 chip。

---

## 2026-11-21 21:4x 首轮不闭合的根因（已修）

**症状**：打包版第一条消息 180s 超时，`event stream ended before the turn settled`。
引擎侧 `turn.completed` 5 秒就写了，界面一条事件都收不到。

**根因不在 SSE**。`POST /turns` 之前先订阅是对的，SSE 线程也确实收齐了
`thread.started` → `turn.completed`。断点在首轮的两段式启动：

1. `map()` 对 `thread_id == None` 的 Prompt 只发 `thread/start`，提示存进 `pending_prompt`；
2. `server.rs` 拿到线程 id 后**在 `handle()` 内部**补发 `prompt/run`。

第 2 步没有经过 `map()` 里 `is_streaming = true` 那一行。`pending_prompt` 又刚被 `take()`，
于是 `main.rs` 的 drain 判据 `is_streaming || pending_prompt.is_some()` 两个都为假 ——
判定「这轮没有引擎回合」，直接跳过 drain。引擎跑完，没人读。

**修法**：补发 `prompt/run` 前置 `is_streaming = true`（`server.rs`，带注释）。

**回归测试**：`first_prompt_of_a_session_runs_its_turn` 改用**延迟 400ms** 的假引擎。
原来的假引擎同步回事件，`handle()` 末尾那次 `pump()` 会顺手捞到，测试在有 bug 时也能过；
延迟后只有 drain 能送达，去掉修复该测试必红（已实测）。

**同时修掉的静默失败**：SSE 线程原来 `Some(Err(_)) | None => break`，握手/404/TLS 错误
全部吞掉，只剩「回合不闭合」。现在错误打到 stderr；`HARNESS_DEBUG_SSE=1` 会打印
订阅、握手、每帧摘要。

**验收**：`cargo test -p harnessd` 全绿（110 lib + 6 集成）；
`SKIP_BUILD=1 ORBIT_BIN=dist/hiq.app/Contents/MacOS/orbit-pi bash scripts/smoke-app.sh`
五项全 PASS（回合闭合/工具 1 次/多会话 2 条/`/sop` 2 节点/UA `hiq/0.1.0`/L7/L4）。

---

## 2026-11-21 20:2x–21:xx 收尾记录（本轮）

| 项 | 结果 |
|---|---|
| 打包版后端发现 | `.app` 内无 `HARNESSD_BIN` 时按 `HIQ_HARNESSD` → `Contents/Resources/bin/harnessd` → `~/.hiq/bin/harnessd` 查找；找不到**直接报错**，不再静默退回进程内执行器（那会把 `/goal` 当普通 prompt） |
| 打包产物 | `bundle-macos.sh` 同时把 `harnessd` 放进 `Contents/Resources/bin/`；`dist/hiq.app` 约 107M |
| smoke 隔离 | `smoke-app.sh` 用临时 `CODEWHALE_HOME`，不再与桌面共用 `/tmp/cw-real6`；`stop_stale_engine_owner` 不会再杀掉正在用的桌面引擎 |
| UA | 出站 `User-Agent` 由 `hiq-proxy` 改写为 `hiq/0.1.0`；真回合后 `/__hiq/health.requests` 递增。引擎源码里硬编码的 `Mozilla/5.0 (compatible; codewhale/…)` 只在内核直连时出现，不是 curl |
| 桌面输入 | 真实窗口点击 composer + 输入 `/goal status` + Return：`~/.hiq/orbit-events.ndjson` 增长，OCR 读到 `/goalstatus` 与「当前没有目标」，未触发模型回合 |
| **L6 `/sop`** | composer 直接可用的编排入口。`<workspace>/.harness/sop.json` 定义 DAG；Script/PreviewBuild 本地执行（LoopForge「No AI where AI is not needed」），Agent 节点发真实回合并在回合结束后按 `SOP_NODE_COMPLETE`/`SOP_NODE_FAILED` 回写，HumanGate 等 `/sop approve|reject`。状态落 `.harness/sop-run.json` |
| L3 收口 | 工具结果三段式**不重写**：引擎原生 `purge` offload + `retrieve_tool_result` 已提供 Full → 句柄 → 精确取回。harnessd 保留 usage 校准、cache guard、压缩触发。见 `docs/UI-CAPABILITY-MATRIX.md` |

**新增测试**：`cargo test -p harnessd` 110 lib + 集成全绿（含 4 个 `/sop` 用例：
确定性节点不花模型回合、Agent 节点真的发回合并按标记推进、HumanGate 等待与放行、
缺 `sop.json` 时如实说明且不产生运行文件）。`cargo test -p harness-orchestrate` 22 passed。

**`/sop` 的最小工作流文件**

```json
{
  "id": "build-test",
  "name": "构建并测试",
  "nodes": [
    {"id": "build", "name": "构建", "kind": {"type": "script", "command": "cargo build"}},
    {"id": "test", "name": "测试", "kind": {"type": "script", "command": "cargo test"}},
    {"id": "review", "name": "评审", "kind": {"type": "human_gate", "ask": "可以合并吗？"}}
  ],
  "edges": [
    {"from": "build", "to": "test"},
    {"from": "test", "to": "review"}
  ]
}
```

**仍然没做的**：`SubSop` 节点在桌面入口会明确失败（子工作流还没接）；
`/sop` 的节点视图目前是 transcript 文本，不是独立面板；物理键盘自动化仍未接入 CI。

---

## 2026-11-21 收尾记录（本轮）

### 18:0x–19:0x 第二轮：目标模式、L5 裁决、自举更新

| 项 | 结果 |
|---|---|
| `CommandBody::Raw` 发送形状 | **修好**。writer 原来走 `to_value(&body)`，会把 `extension_ui_response` 包成 `{"type":"raw",…}`；现在统一走 `to_wire()`，并加了回归测试 |
| `thread/start` 权限同步 | **修好**。直接走 `thread/start` 前先 `sync_access()`，界面切 Supervised 不会从这条路径漏成全放行 |
| 错误信息 | **修好**。harnessd 回给 UI 的错误改为完整 `{e:#}` 链，`POST /v1/threads` 后面会带连接拒绝/HTTP body，不再只有一句话 |
| composer 焦点 | 窗口创建后额外 `defer` 一帧补焦点；窗口重新激活且无焦点时把键盘还给 composer。**键盘注入仍未自动化验证** |
| L5 未决副作用 | 有 `uncertain` receipt 时**硬拦新回合**；`/resolve retry`（标记 rolled_back）或 `/resolve done`（committed）裁决，桌面 composer 直接可用 |
| 目标模式 | 新增 `crates/harnessd/src/goal.rs`。`/goal <目标>` 落盘 `<workspace>/.harness/goal.json`；回合结束后自动续跑，硬上限 8 回合（`HIQ_GOAL_MAX_TURNS`），支持 `/goal status|pause|resume|done|clear`；`GOAL_COMPLETE` / `GOAL_BLOCKED` 停止。UI 增加目标 chip，状态来自 `get_state.goal` |
| 自举更新 | 新增 `scripts/self-update.sh`：harnessd 测试 → 构建 → 打包 → 真引擎 smoke → 原子替换 `~/Applications/hiq.app` → 后台重启；失败不替换。说明见 `docs/SELF-DEVELOPMENT.md` |

**本轮实测**

| 项 | 结果 |
|---|---|
| `cargo test -p harnessd` | **全绿**（106 lib + 集成，含 goal/L5 回归） |
| `cargo test -p orbit-pi composer_layout_tests` | 12 passed |
| `cargo test -p orbit-pi parked_session_cancels_custom_ui_with_a_top_level_flag` | **PASS**（此前唯一红已消） |
| `cargo test -p orbit-rpc` | Raw 回归通过；仅剩 `augmented_path_tests` 因本机 fnm/nvm 路径环境失败，与改动无关 |
| 打包 smoke | **PASS**：`SKIP_BUILD=1 ORBIT_BIN=dist/hiq.app/Contents/MacOS/orbit-pi`，回合闭合、工具 1 次、多会话 2 条、UA `hiq/0.1.0`、L7 `turn.start/turn.end`、L4 召回 |
| 安装/启动 | `~/Applications/hiq.app` 已替换并启动；CGWindowList 看到 `hiq` 窗口 1420×797；`/healthz` ok；OCR 读到 `已连接`、`描述任务…`、项目/会话列表（Full access 是默认档，chip 按设计只显示图标，不显示“完全访问”文字） |

**仍未完成（不要当已做）**

- L3 的“工具结果三段式降级”仍未进 harnessd 主路径；当前只有 usage 校准、自动压缩、cache guard。
- L6 编排仍是 CLI-only（`harness sop`），桌面没有 SOP 入口/节点视图。
- 物理键盘输入、点击 composer 后的真实焦点未自动化验证；只能确认窗口/进程/OCR。
- 目标 chip 的渲染路径已编译、`GetState.goal` 已有端到端测试，但还没有“目标进行中”的真实窗口截图。
- `cargo test -p orbit-pi` 全量未在本轮重跑（只跑了关键子集）。

- **UA 标识**：引擎出站 `User-Agent` 已由 `hiq-proxy` 在进程边界改写为
  `hiq/0.1.0`。真引擎跑一轮后，`proxy.log` 有
  `POST /v1/chat/completions -> 200`，`/__hiq/health` 的 `requests` 同步增加；
  这不是 Mozilla，也不是 curl。实现见 `crates/hiq-proxy/`，启动见
  `scripts/run-hiq.sh`。
- **会话落盘**：`harnessd` 现在写 orbit/pi 兼容的 JSONL，`get_state` 返回
  绝对 `sessionFile`；`SwitchSession` 按文件 `threadId` 走 `thread/resume`。
- **多会话**：一个会话一个 `harnessd` 子进程，各自线程/SSE/日志；真引擎实测
  两个线程同时起回合，两边都收到 `turn.completed`。UI 侧切换仍待解锁后验收。
- **`Prompt失败：POST /v1/threads`**：典型原因是脚本退出后引擎被收走，界面
  仍显示旧连接。现在 harnessd 会把完整原因写 stderr 并回给 UI（含 URL/HTTP
  status/body），连接被拒重试 2 次；`run-hiq.sh` 退出时也会收掉界面，避免
  留下一个假“已连接”的窗口。
- **工作区**：`run-hiq.sh` 不再把启动目录写死进 `HARNESSD_THREAD_BODY`。
  每个会话按自己的 cwd 建线程，切换项目不会继续在旧目录里读写。
- **未验证**：屏幕处于锁屏，UI 点击/OCR 验收未跑。解锁后按
  `docs/ROADMAP.md` §5 的 `smoke-app` 口径补。

### 本轮实测结果（2026-11-21 16:2x–16:3x）

锁屏仍在，但 headless 全链路已跑通，不再是"只有单测"：

| 项 | 结果 |
|---|---|
| `bash scripts/smoke-app.sh` | **PASS**：真引擎 + hiq-proxy + harnessd + orbit-rpc；工具 1–2 次、回合闭合、会话落盘 |
| 多会话 | **PASS**：A 回合 → `NewSession` → B 回合 → 切回 A，历史完整；侧栏扫描（`sessions::load_sessions`）看到 2 条 |
| UA | **PASS**：`/__hiq/health` = `hiq/0.1.0`，requests ≥ 1 |
| `cargo test --workspace` | 全绿 |
| `cargo test -p orbit-rpc` | 全绿 |
| `cargo test -p orbit-pi` | 1935 passed / 1 failed（仍是已知的 `session_park_cancels_custom_ui_with_a_top_level_flag`） |
| `PROFILE=debug bash scripts/bundle-macos.sh` | 产出 `dist/hiq.app`（88M，`dev.hiq.orbit`，ad-hoc） |
| 打包产物自测 | **PASS**：`ORBIT_BIN=dist/hiq.app/Contents/MacOS/orbit-pi SKIP_BUILD=1 bash scripts/smoke-app.sh` |

`orbit-pi --selftest` 现在覆盖两段：

1. 单会话真实回合（工具调用 + marker + 回合闭合 + JSONL 两条消息）。
2. 多会话：新会话独立落盘 → 发第二条 → 切回第一条 → `GetMessages` 含原 marker
   → `sessions::load_sessions()` 同时列出两条（这就是重启后侧栏的数据来源）。

**仍未验证/未完成**（不要当成已做）：

- 真实窗口的点击、输入、OCR —— 锁屏下做不了，`probe-ui.sh` 需解锁后跑。
- 权限三档仍基本是 `auto_approve:true`（Supervised / AutoAcceptEdits 未真正生效）。
- L3–L7 还没迁进 harnessd 桌面主路径（`ROADMAP.md` M4 全上要求）。
- `docs/UI-CAPABILITY-MATRIX.md` 还没写。

### 本轮又修掉的两个真 bug（2026-11-21 16:4x–17:0x）

**1. `HARNESSD_THREAD_BODY` 的 JSON 从来就没送对过**

`run-hiq.sh` 原来写的是：

```bash
: "${HARNESSD_THREAD_BODY:={"auto_approve":true}}"
```

shell 的参数展开在**第一个未转义的 `}`** 结束，而 JSON 对象里正好有一个，
于是默认值实际是 `{"auto_approve":true`（少了结尾的 `}` 和引号）。
打包路径更糟：`open --env` 会再吃掉引号，值变成 `{auto_approve:true`。

`http_engine` 当时用 `.ok().and_then(parse.ok()).unwrap_or({})` 吞掉了错误，
所以配置坏了也"能跑"——只是权限档位/模型这些设置静默失效。

修法：

- `run-hiq.sh` 改成显式 `if [ -z ... ]` 赋值，并在启动前用 `python3 json.loads` 校验；
- 打包启动改传 `HARNESSD_THREAD_BODY_FILE`（文件不会被 `open --env` 改坏）；
- `HttpEngine::try_new` 解析失败直接报错，不再静默回退；`main.rs` 用它。

**2. 残留 runtime owner 会让 UA 悄悄退回 Mozilla**

同一 `CODEWHALE_HOME` 下如果还有旧 app-server 持有
`run/daemon.sock.owner.json`，新引擎会把模型调用路由给旧 daemon，
`CODEWHALE_BASE_URL`（hiq-proxy）被绕过：回合照样成功，但
`/__hiq/health` 的 `requests` 是 0，出站 UA 又是 Mozilla。

`run-hiq.sh` 早就处理了这一点，`smoke-app.sh` 没有——所以 smoke 会出现
"回合 PASS、UA FAIL"。现在两边共用 `scripts/lib/engine-owner.sh`。

### 打包版界面证据（锁屏前截取）

`dist/hiq.app` 启动后用 `CGWindowList` 找到窗口（1420×797，标题 `hiq`），
截图经 `xtask ocr` 识别出：
`hiq` / `新建任务` / `项目` / `AiCareerPlan` / `deepseekharness-data` /
`hiq-ms` / `hiq-ui-probe` / `描述任务…` / `完全访问` / `构建` /
`MCP 0/2` / `已连接`。

这说明打包产物能开窗、侧栏能扫描到项目、composer 与状态栏都渲染出来了；
**没有**证明输入焦点与发送链路（那需要解锁后真敲键盘）。

---

## 决策（2026-11-21，先读这条）

- **UI 主线是 `apps/orbit`**，以 orbit 为根基二开。
- **`crates/desktop` 冻结**，不再投入；是否保留/删除等 V1 验收后单独决策。
- **多会话必须并发独立**（owner 要求：两个会话切换应互不影响），
  不接受"回合中禁止切换"作为最终方案。
- 下一步的计划与验收口径以 [`docs/ROADMAP.md`](ROADMAP.md) 为准；
  本文只保留历史事实、事故规则与已知证据。

---

## 0. 一句话说清这是什么

一个**自研 agent harness**：底座是 codewhale 引擎（我们不改它一行源码），
我们自己写一层 `harnessd` 做融合与控制面，外层用 orbit 做桌面界面。

用户（owner）的核心要求，逐条都是硬约束：

1. **只准 Rust + Go**。出现别的语言就算问题，必须处理掉（`scripts/lang-audit.sh` 守这条）。
2. **不许自研传输**。curl 子进程、手写 WebSocket/SHA-1/base64、手写 HTTP 解析全部禁止 →
   必须用 reqwest / reqwest-eventsource / tungstenite / axum 这类现成库。
3. **需要新能力时先调研开源项目，基于已有项目二开**，不要上来就自己写。
4. **严格按方案做**，方案见 §2，尤其是"不改 engine 源码（禁止 D4）"。
5. **每一步都要能自测通过**，不接受"看起来好了"。

---

## 1. 仓库与运行

```
ghost-guest/hiq-harness   (git@github.com:ghost-guest/hiq-harness.git)
工作目录：/Users/mac_522/Desktop/personal-Agentharness
```

### 目录职责

| 路径 | 职责 | 行数 |
|---|---|---|
| `crates/harnessd` | **核心**。stdio app-server（兼容控制面）+ HTTP runtime API（唯一工具/审批面）；把 orbit 的 35 条命令映射到引擎的 thread/turn；SSE 投影；time-bus 日志 | ~7k |
| `crates/core` `context` `guards` `memory` `orchestrate` `persist` `plugin` | 融合层各自的件（三守卫、上下文策略、记忆、插件宿主） | |
| `crates/cli` | 自带 HTTP/WS 服务端（tungstenite 做 WS） | |
| `crates/desktop` | 桌面壳的 SSE 客户端（reqwest-eventsource） | |
| `crates/xtask` | 工具链：`lint`（事故规则）、`mutate`（变异扫描）、`ocr` | |
| `apps/orbit/crates/orbit-pi` | **界面**（GPUI）。不 fork 不重构，只改适配与展示 | ~30k |
| `apps/orbit/crates/orbit-rpc` | orbit 的 RPC 类型/客户端 | |
| `plugins/*` | **Go** 插件（进程外，stdio JSON-RPC） | |

Rust 侧约 2 万行（`crates/`），orbit 另有约 3 万行。

### 跑起来

```bash
# 引擎（外部二进制，不链接它的 crate）
export HARNESS_ENGINE_BIN=/tmp/kh/codewhale/target/debug/codewhale
export CODEWHALE_HOME=/tmp/cw-real6        # 引擎自己的会话/配置目录

bash scripts/run-hiq.sh                     # 起 harnessd + orbit

# 或先打包，再以 .app 方式启动（通知/焦点行为完整）
bash scripts/bundle-macos.sh
PACKAGED=1 bash scripts/run-hiq.sh
```

`scripts/run-hiq.sh` 默认会：
- `HARNESSD_ORBIT_DUMP=$HOME/.hiq/orbit-events.ndjson`（事件落盘，卡住时直接看内核到底发了什么）
- `HARNESSD_THREAD_BODY={"auto_approve":true}`
- 启动 `hiq-proxy`，把引擎出站 `User-Agent` 改写为 `hiq/<version>`，
  再用 `CODEWHALE_BASE_URL` 把 active provider 指到本地代理。
  Magpie 的 `Agent` 因此显示 `hiq`，而不是 codewhale 硬编码的 `Mozilla`。
  这是进程边界适配，不改引擎源码；代理实现见 `crates/hiq-proxy/`。
- 启动前清理同一个 `CODEWHALE_HOME` 的旧 runtime owner，启动后校验
  `$PORT` 的监听者必须是新引擎 PID。原因：旧引擎没退干净时，macOS 的
  `SO_REUSEPORT` 会让新旧进程共享端口，`/healthz` 照样通，但请求可能被
  分给旧进程，Magpie 于是又显示 `Mozilla`。这是已经踩过的假验证。
- 代理日志 `$HIQ_STATE/proxy.log` 每个请求一行；`/__hiq/health` 返回
  `requests` 计数。判断“引擎有没有走代理”只看这里，不看 Magpie 最新行
  （最新行可能来自别的客户端）。
- 打包启动的界面日志写在 `$HIQ_STATE/app.log`（`open` 启动的进程不继承
  终端输出；没有这个文件，闪退就只剩一句“窗口没了”）。

### 自测命令（这就是"验证通过"的定义）

```bash
cargo run -q -p xtask -- lint                 # 4 条事故规则
bash scripts/gate.sh                          # 门禁：lint + 27 条验收 + 基线阈值
MUTATE=1 bash scripts/gate.sh                 # 加跑变异扫描（约 100 秒）
bash scripts/acceptance.sh                    # 27 行验收矩阵
cargo test --workspace                        # 全量单测
```

**当前实测（2026-11-21 07:5x，本机）**

| 项 | 结果 |
|---|---|
| `xtask lint` | `ok lint：4 条事故规则全部满足` |
| 验收矩阵 | **27/27 PASS**（SKIP 的行会自己说出来，不算成立） |
| 变异扫描 | **26/26 KILLED**，误杀 0 |
| 基线 | pass 1.0 / rework 0.01 / false-kill 0.0 / solver_fail 0 / cache 0.901 |
| `cargo test --workspace` | 433 passed / 0 failed（orbit-pi 单跑 1930 passed，1 条已知设计差异红） |

---

## 2. 方案（完整版）

> 这一节是**最初定的方案**，一字不改地保留判断。实施中的修订放在 §2.6。

### 2.1 一句话

> codewhale 提供"骨头"（沙箱、快照、协议、审批），jcode 提供"神经"（steer 注入点、journal 重放），
> dim 提供"记性"（time-bus 语义），codex 提供"语言规范"（协议形状），openhuman 提供"刹车"（缓存守卫）。
> 五者通过 4 个接缝缝合，**engine 内核一行不改**。

### 2.2 三种融合深度（"不返工"的核心）

| 深度 | 含义 | 适用 | 风险 |
|---|---|---|---|
| **D1 依赖** | **进程依赖**：spawn 引擎的 app-server，只走 JSON-RPC / HTTP | 引擎全部能力 | 零源码耦合，升级 = 换二进制 |
| **D2 缝合** | 在我们自己的 crate 里写适配器，调它的 public API | steer / 协议映射 / model 路由 / 缓存守卫 | 低 |
| **D3 移植** | 抄源码进来（带来源注释） | dim time-bus 语义、jcode injection point | 中，要记来源 |
| **D4 改 engine 源码** | —— | **禁止** | 唯一会导致返工的操作 |

`scripts/check-engine.sh` 是 D4 红线的物理保障：工作区里任何 crate 依赖引擎、或 path 依赖逃出仓库 → 直接红。

### 2.3 架构图

```
┌────────────────────────────────────────────────────────────┐
│  orbit（桌面 UI，apps/orbit，不 fork 不重构）                │
└────────────────────────────────────────────────────────────┘
        │ 接缝①：orbit ⇄ harnessd（35 命令 + SSE 事件流）
        ▼
┌────────────────────────────────────────────────────────────┐
│  harnessd —— 我们自己的 crate                                │
│  ┌──────────────────────────────────────────────────────┐  │
│  │ 适配层  orbit-compat    35 命令 → thread/turn 映射    │  │
│  │        model-router     provider/模型/effort 档位      │  │
│  ├──────────────────────────────────────────────────────┤  │
│  │ 融合层                                                │  │
│  │   steer-gate   ← jcode 注入点                         │  │
│  │   time-bus     ← dim time-bus 六条                    │  │
│  │   cache-guard  ← openhuman PromptCacheGuard           │  │
│  │   guards       ← 现项目 guards crate（三守卫）         │  │
│  │   hook-host    ← Go/任意语言插件（stdio JSON-RPC）      │  │
│  ├──────────────────────────────────────────────────────┤  │
│  │ codewhale engine（55.8 万行，D1 进程依赖，零改动）      │  │
│  └──────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────┘
```

### 2.4 五源分工（谁贡献什么，为什么是它）

| 来源 | 贡献 | 为什么 |
|---|---|---|
| **codewhale** | 执行骨架：turn 循环、工具、sandbox（seatbelt+bwrap）、execpolicy、每轮快照、审批、LSP、compaction、checkpoint | 唯一七机制全绿的候选；MIT；DeepSeek 原生；协议兼容 codex |
| **jcode** | steer 注入点、`batch` 并行上限、journal 式重放、provider 插件化范本 | steer 有两处精确注入点（`turn_streaming_mpsc.rs:1431-1450`），比 codex 的 `turn/steer` 更细；但它缺沙箱/快照，只能供机制不能当底座 |
| **dim** | time-bus 六条 + `context_policy` 保留窗口 | 与我们的 L0 近同构，是全场最好的时间线语义；但 alpha + rutis 依赖 → 只抄语义 |
| **codex** | 协议语言规范（JSON-RPC 无 `jsonrpc` 字段、反向 request、通知 vs 应答）、`item/*` delta 粒度、execpolicy DSL、apply_patch 格式 | codewhale 的协议本来就是它的分叉，沿用等于免费拿到生态兼容 |
| **openhuman** | `PromptCacheGuardMiddleware`（缓存前缀冻结 + miss 归因）、TokenJuice 压缩 | 缓存命中是实测 96.9% 的关键；它是唯一把"何时不能压缩"写进中间件的实现 |
| **grok-build** | 两遍压缩（先摘要再重写）、逐子进程 seccomp | 压缩质量明显更高；仓库已停更，只抄算法 |
| **现项目** | 三守卫（失败熔断 / 阶梯 / 只读螺旋）、收据与 uncertain 阻塞、effort 档位与 Magpie 映射 | 已在真机跑出来的东西，`crates/guards` 可直接搬 |
| **Go 插件层** | 工具、集成、hooks、审批判定 | owner 的语言偏好；进程外崩溃隔离，跨平台单二进制 |

### 2.5 五个 Sprint（原始排期）

| Sprint | 内容 | 深度 | 验收 | 工期 |
|---|---|---|---|---|
| **S0 地基** | 引擎不进 `Cargo.toml`，只走外部二进制 + 协议 | D1 | 两仓独立构建；harnessd 通过协议完成一次策略判断 | 2 天 |
| **S1 接缝① 打通** | 35 命令映射；SSE 事件流；Prompt 能真跑一轮 | D2 | orbit 能发一条消息，看到流式回复和工具调用 | 5 天 |
| **S2 模型 + 会话** | model-router、`thread/fork`、`GetEntries`、session 持久化 | D2 | 切换模型/档位生效；fork 能跑到不同结论 | 4 天 |
| **S3 融合件** | steer-gate、guards 三件、cache-guard、time-bus log | D2+D3 | 流式中途插话生效；10 个长任务不被误杀；压缩前后缓存命中 >90% | 6 天 |
| **S4 插件层** | hook-host（Go stdio）、握手、崩溃隔离、6 个事件 | D2 | 写一个 Go 插件，deny 一条命令，内核记录并继续 | 5 天 |
| **S5 评测与固化** | 20 任务评测集 + 跑分器 + 回归门 | — | 通过率/返工率/误杀率有基线数字 | 4 天 |

（26 个工作日。S1 结束就能"看见东西"，刻意安排——早看见能早纠正方向。）

### 2.6 四个接缝的设计要点

**接缝① orbit ⇄ harnessd：35 条命令全部映射，一个不删，UI 一行不改。**

- `Prompt` → `thread/start` + `turn/start`（`turn/start` 自带 `model`/`effort`/`approvalPolicy`）
- `Steer`/`FollowUp` → `turn/steer`；`Abort` → `turn/interrupt`
- `SetModel`/`CycleModel`/`SetThinkingLevel` → 我们自己的状态，下次 `turn/start` 带上
- `GetMessages`/`GetEntries` → `thread/items/list` + 形状转换
- `Fork`/`CloneSession` → `thread/fork`；`Compact` → `thread/compact/start`
- `GetSessionStats` → `thread/tokenUsage/updated` 累积成快照
- **`Auth*` 与 `Quota*` 六条不伪造**：诚实返回"不适用"，UI 上隐藏这些面

**接缝② 融合层 ⇄ engine（只调 public API）**

| 融合件 | 挂载点 | 来源 |
|---|---|---|
| steer-gate | `turn/steer` 注入时机 | jcode + codex |
| guards | 工具执行前的 policy 层 | `crates/guards` |
| cache-guard | 压缩触发前 | openhuman |
| time-bus | 事件出口，统一 append-only log | dim 六条 |
| hook-host | 进程外插件，工具调用前后 | 自定（接缝④） |

**接缝③ 模型层**：provider（deepseek/magpie/anthropic/openai）+ effort 档位映射 + 缓存前缀守卫。
实测引擎是 **9 档**：`auto, off, minimal, low, medium, high, xhigh, ultra, max`（方案原写 7 档，已修正）。

**接缝④ 插件层（Go，stdio JSON-RPC）**，五条规则各对应一次真实失败：

1. `plugin/hello` 必须带 `protocol` 版本；不匹配 → 启动即失败，不降级
2. 插件声明 `caps`，内核复核；**插件不能放宽 execpolicy**
3. 插件崩溃 → 标记不可用，内核不崩；连续 3 次崩溃自动禁用
4. 工具返回 `uncertain` → 收据记 `Uncertain` 并阻塞（防重复副作用）
5. 插件**不得直接写日志/状态**，只能通过返回值（保 time-bus 的"日志是真相"）

可用事件：`tool.pre` / `tool.post` / `turn.start` / `turn.end` / `compact.pre` / `guard.deny`。

### 2.7 实施后的修订（原文保留，改动在此说明）

| 原文 | 实施 | 为什么 |
|---|---|---|
| engine 作为 lib 依赖 | **改成 spawn app-server + 协议**（D1 进程依赖） | 编译面（55.8 万行单 crate 无 feature gate）、升级面（上游重构内部类型不影响我们）、否决权不受影响（审批本来就是反向 request） |
| submodule + "无 diff" CI 检查 | **引擎不进 `Cargo.toml`** + `scripts/check-engine.sh` | 更硬的等价物：编译期就不存在这个依赖，不可能改到源码。代价：部署多带一个二进制 |
| effort 7 档 | **9 档** | 实测引擎枚举 |
| 35 命令 | 36 个变体（`CommandBody` 实际数） | 数了一遍 |

---

## 3. 已经踩过的坑：**不许再犯**（每条都有 lint 或测试守着）

### 3.1 四条事故规则（`crates/xtask/src/lint.rs`，已接进门禁）

| # | 规则 | 对应事故 |
|---|---|---|
| 1 | `http_engine::thread_body()` 必须含字面量 `body["auto_approve"]` 兜底 | 引擎 `auto_approve:false` 时发 `approval.required` 后只发 keepalive，而 harnessd 不实现审批 UI → 回合永远 `in_progress`，用户看到"一直没反应" |
| 2 | `ensure_stream()` 必须比对 `same_thread` | `thread/start` 换了线程但没换订阅 → 新会话的回合永远等不到 `turn.completed` |
| 3 | `drain_async_events` 必须 per-batch 调 `on_batch` | 事件攒到回合末才吐 → 用户"只看到结束，看不到过程" |
| 4 | 启动脚本里不许出现 `auto_approve.*false`（探针除外） | 同上第 1 条 |

**红方向必须自己验过**：去掉兜底后要看到 `!! http_engine::thread_body() 没有兜底 auto_approve` 和 `FAIL lint：1 条规则没满足`。曾经因为规则 grep 的词被自己的注释命中，红方向静默变绿——所以规则用字面量匹配。

### 3.2 必须记住的不变量

1. **回合结束的权威信号是引擎的 `turn.completed`**。`turn.failed`/`turn.cancelled` 在 `http_engine.rs` 里归一化。
   `turn.end` 日志只有一个写点（`server.rs:461-462`）；`SafePoint::TurnDone` 是下游副作用；
   drain 的 idle/timeout 退出、`is_terminal()` 的 `agent_end`/`error` **一个字都不写日志**。
2. **订阅线程必须等于当前线程**。SSE 是**单订阅者**，且订阅必须先于 POST。
3. **事件名和方法名是两套方言**：`ui_kind_for()` 投影的是事件名（`usage`、`text_delta`）；
   `on_notification` 收到的是引擎方法名（`thread/tokenUsage/updated`、`item/agentMessage/delta`）。
   **匹配错一个，静默得到 0 条**——这个坑踩过两次（`agent_settled`、`usage`）。
4. **事件要边产生边写 + flush**，不许攒。
5. **`log.project().turn_open` 只是保守近似**，有已知假开启（`turn.start` 写在 `engine.request()` 之前，
   请求被拒就永远开着）。真正的真相仍是 `turn.completed`。

### 3.3 界面侧的形状要求（错一个就白屏 / 空列表）

- `ChatMessage::from_value` 需要**顶层 `role`**
- 文本必须在 `content: [{type:"text", text}]`
- 模型条目需要 `id` + `name` + `provider`（三个 `?` 在 `filter_map` 里，缺一个整条消失）
- 会话统计需要 `{"contextUsage":{tokens,contextWindow,percent}}`

### 3.4 自研传输一律禁止（已清零，别加回来）

- `grep -rn 'Command::new("curl")'` 全仓为空（harnessd 早期、desktop 都是 curl 子进程，已换成 reqwest / reqwest-eventsource）
- CLI 的 WS 用 `tungstenite`；曾有手写 SHA-1/base64 + 手写 HTTP 解析，已删
- **已知未改**：`crates/cli` 的普通 HTTP 仍是手写解析。实测 `tiny_http` 不可行
  （`Protocol(SecWebSocketAcceptKeyMismatch)`，它自己写 101 但 tungstenite 要算 `Sec-WebSocket-Accept`）。
  **需要改成 axum + tokio-tungstenite，或拆两个端口**。这是"待办"，不是"已完成"。

---

## 4. 当前状态：什么能用，什么不能

### 能用的（真引擎实测过）

- 发消息 → 流式思考 + 工具调用 + 文本，**边产生边显示**（不再等回合结束）
- 活动条三行结构：`<工具名> <命令前 72 字>` / `│ 思考末行或一言` / 右侧 `已工作 · tok/s`
- 一言（16 条中文名句，每 6 秒轮换）用 `ShimmerText` 彩色流动
- 新建会话 / 切会话 / fork / resume 由同一条不变量管着（3 个真引擎探针 PASS）
- 模型列表、上下文用量百分比接的是真实数值
- 审批卡死已修（`auto_approve` 默认 true）+ 探针守着

### 不能用的 / 已知缺陷（**照实写，别当成能做**）

| 缺口 | 位置 | 严重度 | 说明 |
|---|---|---|---|
| 中途切会话（第 5 格） | `apps/orbit` + 会话池 | 中 | harnessd 单进程切线程的老缺陷已绕开：现在每个会话独立 harnessd/线程/SSE。真引擎并发 2 回合已验证；UI 层 `⌘1/⌘2` 与切回历史待解锁后验收 |
| CLI 普通 HTTP 手写解析 | `crates/cli/src/server.rs` | 中 | 需换 axum/tokio-tungstenite 或双端口 |
| `session_park_cancels_custom_ui_with_a_top_level_flag` | orbit-pi | 中 | 设计差异：缺 extension-UI 子协议。要么补协议，要么正式声明不支持 |
| §9 UI 探针 SKIP | `scripts/acceptance.sh` | 中 | 只在屏幕解锁时跑；锁屏下 SKIP 会自己说出来 |
| ~~界面"一阵一阵"~~ | `transcript_view.rs` | — | **已修**（见 §5.1）。根因不是时序，是"调试标记只挂了第一行"掩盖了布局差 |
| zh-CN.yml 还有 ~158 个 `pi` 字样 | `apps/orbit/crates/orbit-pi/locales/` | 低 | 需要逐个判断，不能全局替换 |
| X/Twitter 上的候选调研 | — | 低 | 需要登录态 |

---

## 5. 接手后请优先做的三件事

### 5.1 界面"一阵一阵"（**已修，2026-11-21**）

用户原话："思考和工具调用不连续，思考完要停顿一下，然后才显示工具调用，然后工具调用后又停顿一下，参考 workbuddy，让这个连续起来。"

**根因不是时序**（事件从 `drain_async_events` 起就是边产生边 flush 的），是布局在跳：
运行中活动组展开（`show_work = paint.live || …`），组内每张工具卡片又按
`agent_calls.open_by_default(false)` 自动展开，参数和输出一起摊开 —— 每来一个工具就长高一大块。

**修法**：运行中不给卡片自动展开。
```rust
let tool_open = explicit_open || (!live && agent_calls.open_by_default(false));
```
跑的时候每张卡片只有一行标题（当前命令本来就在活动条第一行），用户自己点开的照旧展开，
回合结束后再按偏好显示。改完 `cargo test -p orbit-pi` **1933 passed / 1 failed**
（唯一红的是已知的 `session_park_cancels_custom_ui_with_a_top_level_flag`）。

**顺带修掉一个真 bug（这是上一轮卡住的原因）**：
`debug_selector("working-indicator")` 之前挂在三行结构的**第一行**头上，
于是"指示器底部"落在第二行上方 —— 贴底距离凭空多一行（24px → 46px），
既让测试红，也会让滚动贴底的判断偏移。标记已挪到整个指示器容器上。
上一轮两次改法被否，其实不是产品意图冲突，是这个 bug 把指标搅了。

### 5.2 中途切会话（第 5 格）

已按“一会话一 harnessd”落地，不再靠单进程换线程。剩下的是 UI 验收：
A 跑长任务时切 B、B 发消息、切回 A 看完整过程；屏幕解锁后跑
`docs/ROADMAP.md` §5 的 smoke-app。

### 5.3 CLI HTTP 换库

把手写 HTTP 解析换成 axum + tokio-tungstenite（或双端口）。
注意：不能为了换库而破坏 `crates/cli/tests/relay_e2e.rs` 的两个 e2e（它们真抓过两个 bug：
`BufReader` 预读 WS 帧、非阻塞 socket 的 `EAGAIN`）。

---

## 6. 干活时的规矩（owner 明确要求过的）

1. **先有验收，再动实现**。写不出会红的断言，就别改代码。
2. **红方向必须自己验一遍**。改坏了要真红，不能靠"我觉得"。
3. **空比红更危险**。SKIP、`|| echo 0`、静默跳过，都必须在输出里说出来。
4. **不许伪造**。`Auth*`/`Quota*` 这类不适用就诚实返回不适用，别编假实现。
5. **不许自研已有轮子**，先调研再二开。
6. **只 Rust + Go**。
7. 变更后跑：`xtask lint` → `gate.sh` →（必要时）`MUTATE=1 gate.sh`。

---

## 7. 相关文档索引

| 文档 | 内容 |
|---|---|
| `docs/KERNEL-FUSION-PLAN.md` | **方案原文**（本文 §2 的来源，带修订表） |
| `docs/KERNEL-STATUS.md` | 1483 行施工日志：每个结论的文件行号、7 行线程×订阅状态表、已知缺口 |
| `docs/KERNEL-RESEARCH-AND-PLAN.md` | 选型调研（为什么是 codewhale 当底座） |
| `docs/KERNEL-PLAN-V3.md` | V3 计划与 20 任务评测集 |
| `docs/KERNEL-ANALYSIS-V2.md` | 七个机制的全绿分析 |
| `docs/orbit-harness.md` | orbit 侧集成与教训 |
| `IMPLEMENTATION.md` | 最初的需求文档 |
| `docs/EVIDENCE.md` | 证据与跑分 |
