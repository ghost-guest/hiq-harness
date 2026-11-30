# HIQ

HIQ 是一个个人使用的桌面 Agent Harness：macOS 原生桌面层、Windows x64
桌面版，Rust 内核，Go 插件。

它把「能长期工作的 Agent」需要的几件事放在同一个进程边界里：

- 事件日志是事实，模型上下文只是可重建的投影
- 多轮工具调用、守卫、压缩、记忆、持久化和编排
- 通过 MCP 接入 Rust / Go 插件，不在 Harness 内引入第三种运行时
- 手机作为同一会话的远程客户端；局域网直连，或通过自建中继公网访问

详细设计、事故复盘和验收口径见 [`docs/HANDOFF.md`](docs/HANDOFF.md)，源码调研结论见
[`IMPLEMENTATION.md`](IMPLEMENTATION.md)。0.2.26 的安装包、限制和校验和见
[`docs/RELEASE-0.2.26.md`](docs/RELEASE-0.2.26.md)。

## 下载安装

从 [GitHub Releases](https://github.com/ghost-guest/hiq-harness/releases) 下载：

- **macOS 13+（Apple Silicon）**：`HIQ-<version>-aarch64.dmg`
- **Windows 10 1809+ / 11 x64**：`HIQ-<version>-x86_64-Setup.exe`
  或免安装的 `HIQ-<version>-x86_64-pc-windows-msvc.zip`

当前的 macOS DMG 使用 ad-hoc 签名，没有 Apple Developer ID 公证；Windows
安装包也未做代码签名。首次启动时系统可能显示 Gatekeeper / SmartScreen
警告，这是发布渠道的签名限制，不代表安装包损坏。校验和随每个 Release
一起提供，下载后请先核对 SHA256。

Windows 构建只支持 x64：不支持 ARM64、386、Linux 或 macOS Intel。Windows
上的 RTK 命令过滤暂不启用（RTK 的 HIQ 接入依赖 bash 执行壳）；其他桌面能力
按 macOS 同一套 Rust 内核和 Dima App Server 运行。模型服务需要在设置中配置
可用的 OpenAI 兼容 Provider（例如本机 Magpie 或其他中转），安装包不内置密钥。

Windows 的路径、外部 Agent、通知、回收站、worktree 脚本和 CI 约定见
[`docs/WINDOWS-SUPPORT.md`](docs/WINDOWS-SUPPORT.md)。

## 从源码构建

在 macOS 上构建、跑测试、打包、执行 packaged E2E，然后原子替换并重启安装版：

```bash
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
bash scripts/self-update.sh
```

安装位置是 `~/Applications/HIQ.app`。只想从源码启动调试版：

```bash
bash scripts/run-hiq.sh
```

Windows x64 需要在 Windows + PowerShell 7、Node.js、Go 1.24+、Inno Setup 6
和 MSVC 工具链环境执行：

```powershell
./scripts/bundle-windows.ps1
```

脚本会构建 Rust sidecar、下载并校验 Dima / XERJ / RTK / agent-desktop，
生成 portable zip 与 Inno Setup 安装包。

常用验证：

```bash
cargo test
cargo run -p harness-cli -- selftest
cd plugins && go vet ./... && go build ./...
HIQ_APP=dist/HIQ.app python3 scripts/beacon-e2e.py
```

## 桌面能力

桌面层负责会话、任务、工作区、实时流、审批、用量和设置；真正的 Agent 循环仍在
Rust 内核与 Dima App Server 之间。当前已接入：

- **会话与工具**：新建/切换/恢复会话，流式文本、工具卡、审批和取消
- **记忆**：全局 / 角色 / 项目三层，只把标题索引注入提示词，正文按需读取
- **角色**：在设置中创建，也可以在输入框用 `@角色` 选择；角色绑定新会话
- **插件**：官方插件只接受 Rust 或 Go 二进制，通过 JSON-RPC over stdio / MCP 接入
- **Computer Use**：通过桌面辅助功能树观察和操作，不猜坐标
- **浏览器控制**：通过 CDP 连接 Chrome / Chromium，结构化读取页面并执行动作
- **外部 Agent**：把任务交给 Codex、Claude Code、Pi、OpenCode 等独立进程协同
- **手机互联**：局域网配对，或使用用户自建的中继
- **XERJ 检索**：内置 `xerj-org/xerj` 的 Rust MCP 插件，提供本地代码/文档检索、
  语义/混合搜索、记忆与 RAG；HIQ 自动启动本地节点，数据放在
  `~/Library/Application Support/HIQ/xerj`
- **RTK 命令过滤**：内置 Apache-2.0 的 `rtk-oss`，在 Dima 的执行 shell 里透明
  改写 `git status`、`cargo test` 等命令，压缩工具输出；不新增 MCP 工具，也不
  改工具定义。Windows 当前只随包附带二进制，不启用 bash 包装器。详见
  [`docs/RTK-INTEGRATION.md`](docs/RTK-INTEGRATION.md)
- **Agent Beacon 活动与项目记忆**：内置 `Asymptote-Labs/agent-beacon` 的 Go
  采集器和 MCP server，记录本机会话活动，并按需召回经人工批准的项目记忆。
  数据固定放在 `~/Library/Application Support/HIQ/beacon`（Windows 为
  `%LOCALAPPDATA%\HIQ\beacon`），不读写用户自己的 `~/.beacon`，默认关闭上游
  CLI 遥测和 Cloud 连接。通过 Dima `session.mcp_temporary` 按会话挂载，不进入
  system prompt。详见
  [`docs/BEACON-INTEGRATION.md`](docs/BEACON-INTEGRATION.md)
- **100x Engineer Skills**：默认内置 MIT 许可的 13 个 `100x` skill
  （规划、mockup、overnight、评审、属性验证、报告等），启动时落到
  `~/.agents/skills`，不覆盖用户已安装的同名 skill。详见
  [`docs/100X-BUNDLED-SKILL.md`](docs/100X-BUNDLED-SKILL.md)
- **Agent Beacon Skills**：额外内置 `beacon-memory-recall` 和
  `beacon-memory-distill` 两个 MIT skill，和 100x 一样落到
  `~/.agents/skills`，不覆盖用户自己的同名目录

## 手机互联

### 局域网

在「能力 → 手机互联」点击启动，桌面会生成一次性配对链接。手机和 Mac 在同一网络时，
扫码或打开链接即可配对。设备 token 只保存 SHA-256 哈希；配对完成后，手机连接的是
同一批 HIQ 会话。

### 自建中继（公网）

中继是独立进程，不依赖 HIQ 桌面 App 常驻。把它部署在你自己的 VPS：

```bash
cargo build --release -p hiq-relay

./target/release/hiq-relay \
  --listen 0.0.0.0:8787 \
  --public-url https://relay.example.com \
  --data /var/lib/hiq-relay
```

首次启动时终端会打印一次主人凭证。不要把它提交到 Git，也不要把
`~/.hiq/gateway/config.json` 或 `~/.hiq/relay/store.json` 放进仓库。

用 Caddy 终止 TLS，再反向代理到中继：

```caddyfile
relay.example.com {
  reverse_proxy 127.0.0.1:8787
}
```

在 `HIQ → 能力 → 手机互联` 中填写中继地址和主人凭证，点击「保存并应用」：

1. 桌面签发加入码和加入链接，可复制或刷新
2. 手机打开加入链接，提交申请并显示四位核对码
3. 在桌面核对四位码，点「同意」
4. 手机拿到一次性的设备凭证，通过 `/mobile-ws` 连接同一套会话协议

中继只按信封路由头转发请求，不解析业务负载，也不持久化会话；它不是端到端加密。
公网部署必须使用 HTTPS，并建议只允许自己的域名和 VPS 访问。

## 缓存与上下文

HIQ 的缓存策略只改 Harness / 内核自己的行为，不依赖某个中转或上游的特殊能力：

- 固定 system prompt、工具定义和工具顺序
- 每条线程使用独立的会话 affinity，避免不同会话共用粘性
- 长上下文按物理块对齐，稳态目标 ≥ 99.5%
- 缓存即将失效时才压缩；压缩只改投影，不改事实日志
- 工具结果按 Full → Summary → DiskRef 三段式降级
- 逐轮预热只重放原请求，唯一语义变化是 `max_tokens = 1`
- RTK 只缩小当前工具结果 `d`，不修改稳定前缀 `P`；不新增工具定义，不写
  system prompt

实际命中率必须报告口径：哪个 session、是否含冷启动、逐请求还是会话累计、
`in` / `cache_read` 来自哪份文件。推导和验收见
[`docs/CACHE-HIT-RATE-LAW.md`](docs/CACHE-HIT-RATE-LAW.md) 与
[`docs/CACHE-BENCHMARK.md`](docs/CACHE-BENCHMARK.md)。

## 项目结构

```text
crates/
  core/             事件日志、主循环、协议
  guards/           守卫
  context/          预算、降级、压缩、缓存
  memory/           长期记忆
  persist/          收据、检查点、租约
  orchestrate/      DAG 编排
  plugin/           Go 插件宿主
  cli/              命令行入口
  hiq-gateway/      手机网关与中继连接器
  hiq-relay/        可独立部署的公共中继
  hiq-capabilities/ 角色、记忆、能力快照
  hiq-xerj/          XERJ 的 Rust MCP launcher
  hiq-rtk-shell/     RTK 的透明 bash 包装器
  hiq-desktop-launcher/ Windows 启动器与环境装配
plugins/hiq-beacon/    agent-beacon 的 Go launcher 与官方插件清单
apps/orbit/           基于 Orbit 的 GPUI 桌面层（Rust）
plugins/            Rust / Go 插件
scripts/            构建、打包、E2E、自更新
docs/               设计、证据、复盘和路线图
```

## 设计纪律

- **日志是事实。** 消息上下文能由日志重建，不能反过来用上下文冒充历史。
- **不自发明。** UI、协议、缓存和守卫优先搬经过验证的开源实现，再做最小适配。
- **错误向上抛。** 不用 `unwrap_or_default()` 静默吞错。
- **守卫只拦相同失败。** 成功即重置；轮询、长任务和合法重试不能被误杀。
- **先验证再宣布完成。** 源码通过不等于安装版通过；桌面/网关改动必须跑
  `scripts/self-update.sh`。

## 开源参考

HIQ 的产品与实现参考了 **Orbit** 和 **Dima** 两个项目，并借鉴了 Cindy、ccpocket、
OpenAI Codex、pi、Octet、Deva、Letta、kiso、CodeWhale、OpenCode、maka、Raven
以及 **XERJ**、**RTK**、**agent-beacon** 等其他开源项目的协议、交互和 Harness
机制。各项目的具体来源、适配范围和许可证边界记录在 `docs/` 与代码注释中。
