# HIQ 0.2.25

发布日期：2026-11-29

这个版本内置 `Asymptote-Labs/agent-beacon` v1.3.68，为 HIQ 增加本地活动
采集、按需召回的项目记忆和 11 个 Beacon MCP 工具。macOS Apple Silicon
DMG、Windows x64 安装包和免安装 zip 使用同一份 0.2.25 源码构建。

## 下载

| 平台 | 文件 | 说明 |
|---|---|---|
| macOS 13+ / Apple Silicon | `HIQ-0.2.25-aarch64.dmg` | ad-hoc 签名，未公证 |
| Windows 10 1809+ / 11 x64 | `HIQ-0.2.25-x86_64-Setup.exe` | 当前用户安装，无需管理员权限 |
| Windows x64 | `HIQ-0.2.25-x86_64-pc-windows-msvc.zip` | 解压后运行 `HIQ.exe` |

## 校验值

| 文件 | SHA256 |
|---|---|
| `HIQ-0.2.25-aarch64.dmg` | `50e41b31a7d3d1f14cd216a925231add6caeca72f2c0e77347fae4377326a462` |
| `HIQ-0.2.25-x86_64-Setup.exe` | `7a06f34d754dffd3d4311a4a4e98e9bf6cb16710b9ca7a5f995e4d35c3c8163d` |
| `HIQ-0.2.25-x86_64-pc-windows-msvc.zip` | `2d42d2591bb2f8d3213d98a3e10fbf840a328521d72b6c8cac502c678b414fd7` |

每个产物旁都有对应的 `.sha256` 文件。下载后先核对：

```bash
# macOS / Linux
shasum -a 256 HIQ-0.2.25-aarch64.dmg

# Windows PowerShell
Get-FileHash -Algorithm SHA256 .\HIQ-0.2.25-x86_64-Setup.exe
```

## 主要内容

- **Agent Beacon 本地活动**：`hiq-beacon` Go 启动器把 Dima 的 session、
  prompt、工具调用与结果、assistant 消息和 token usage 转成上游已接受的
  Pi-family envelope，再由 `beacon-hooks` 写入 HIQ 自己的
  `runtime.jsonl`。事件异步发送、队列 256、单事件 2 秒超时，Beacon 故障不会
  阻塞 Agent。
- **按需项目记忆**：通过 Dima `session.mcp_temporary` 挂载 Beacon 的 11 个
  MCP 工具（活动检索、记忆检索/上下文、Intel）。不把工具或记忆正文写进
  system prompt，只在会话建立时加入一次固定工具定义，后续回合前缀稳定。
- **数据隔离**：只使用 `~/Library/Application Support/HIQ/beacon`（Windows
  为 `%LOCALAPPDATA%\HIQ\beacon`），不读写用户已有的 `~/.beacon`。强制
  `BEACON_TELEMETRY=0`，不启用 Beacon Cloud，不自动安装 Claude/Codex
  hooks。
- **Beacon Skills**：内置 MIT 许可的 `beacon-memory-recall` 和
  `beacon-memory-distill`，与 100x 一样落到 `~/.agents/skills`，不覆盖用户
  已有同名目录。
- **Windows x64 打包**：Windows 发布脚本下载并校验上游
  `beacon_1.3.68_windows_amd64.zip`（SHA256
  `8572bd2a2a49c793f726e0ab66b657b02282b370fd4db180d1f285a3879fb277`），
  带入 `beacon.exe` / `beacon-hooks.exe`，同时构建 Go 启动器。
- **许可证**：上游固定 commit
  `bb827b99d0ef6089db2e9d6b5c959ed426cc6dd8`，MIT。许可证与 NOTICE 随
  macOS DMG 和 Windows 安装包分发。

## 验证范围

- `cargo test -q -p orbit-dim-bridge`：11 + 23 个测试通过。
- `cargo run -p harness-cli -- selftest`：全部通过。
- Orbit 桌面测试：`2428 passed / 0 failed / 5 ignored`。
- `beacon-smoke.sh`：六类 hook envelope、11 个 MCP 工具、隔离 HOME、
  telemetry off 全部通过。
- `scripts/beacon-e2e.py`：真实模型在隔离 Dima daemon 中实际调用 `exec` 和
  Beacon `get_memory_context`；runtime JSONL 出现 `session.started`、
  `prompt.submitted`、`tool.invoked`、`tool.completed`、`token.usage`、
  `session.ended`。
- `RUST_MIN_STACK=16777216 bash scripts/self-update.sh`：6/6 PASS，包含
  release 打包、Beacon smoke、packaged capability E2E、手机网关、自建中继、
  真实模型 Beacon E2E、原子替换和重启。
- 安装版：`CFBundleShortVersionString = 0.2.25`，
  `dima-bridge --version = hiq-orbit-dim 0.2.25`，
  `hiq-beacon --version = 0.2.25 (agent-beacon 1.3.68)`，
  `codesign --verify --deep --strict` 通过。
- DMG 挂载验证：版本 0.2.25、`Applications` 链接存在、三个 Beacon 二进制
  存在、codesign 完整性通过，SHA256 复核通过。
- Windows CI：[run 46278356690](https://github.com/ghost-guest/hiq-harness/actions/runs/46278356690)
  在 `windows-2022` 上成功（25m28s）。下载的 artifact 通过 ZIP CRC 校验；
  免安装 zip 内已确认 `bin/beacon.exe`、`bin/beacon-hooks.exe`、
  `bin/hiq-beacon.exe`、`licenses/beacon-LICENSE` 和
  `licenses/beacon-NOTICE` 齐全，两个发布产物的 SHA256 与随附
  `.sha256` 文件一致。

## 已知限制

- macOS DMG 只有 `aarch64`（Apple Silicon）版本；没有 Intel DMG。
- macOS 构建使用 ad-hoc 签名，**没有 Apple Developer ID 公证**。首次打开
  可能需要在 Finder 中右键 → 打开，或在系统设置中允许。
- Windows 安装包和 exe **没有代码签名**。SmartScreen 可能显示“未知发布者”；
  请核对 Release 页面提供的 SHA256 后再运行。
- Windows 仅支持 x64。不支持 ARM64、386、Linux、macOS Intel。Windows 10
  22H2 Build 19045 在支持范围内。
- Beacon 默认只采集本机事件；不配置 Cloud token 时，跨机器记忆不会同步。
  `beacon-memory-distill` 中需要联网的 evaluator 步骤必须先得到用户明确同意。
- 安装包不包含模型 API key。首次启动需要在 Provider 设置中配置可用的
  OpenAI 兼容服务。
- Windows GUI 由 `windows-2022` 原生 MSVC CI 构建与打包；GUI 行为仍需在实体
  Windows 机器上手工验收。
