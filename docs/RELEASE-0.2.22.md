# HIQ 0.2.22

发布日期：2026-11-29

这个版本把 HIQ 从“macOS 源码自更新”推进到可对外分发的桌面版本：
macOS Apple Silicon DMG、Windows x64 安装包和免安装 zip 使用同一份
0.2.22 源码构建。

## 下载

| 平台 | 文件 | 说明 |
|---|---|---|
| macOS 13+ / Apple Silicon | `HIQ-0.2.22-aarch64.dmg` | ad-hoc 签名，未公证 |
| Windows 10 1809+ / 11 x64 | `HIQ-0.2.22-x86_64-Setup.exe` | 当前用户安装，无需管理员权限 |
| Windows x64 | `HIQ-0.2.22-x86_64-pc-windows-msvc.zip` | 解压后运行 `HIQ.exe` |

## 校验值

| 文件 | SHA256 |
|---|---|
| `HIQ-0.2.22-aarch64.dmg` | `c29886097b995376abbac8de4193a0f96d0c1980cdf671d9b49be272a5f68fbc` |
| `HIQ-0.2.22-x86_64-Setup.exe` | `799d9529ad3ef4d14cc5ab3b73d125e8c32b46c37c0d7a4f70daaa9db2aecaad` |
| `HIQ-0.2.22-x86_64-pc-windows-msvc.zip` | `db040ceade5d40bc6ac6b0add0564003c641704077aa43f001ec8fad31986a22` |

每个产物旁都有对应的 `.sha256` 文件。下载后先核对：

```bash
# macOS / Linux
shasum -a 256 -c HIQ-0.2.22-aarch64.dmg.sha256

# Windows PowerShell
Get-FileHash -Algorithm SHA256 .\HIQ-0.2.22-x86_64-Setup.exe
```

## 主要内容

- **Windows x64 桌面版**：使用 Orbit 的 GPUI 桌面层和 Dima App Server；
  sidecar、Dima bridge、XERJ、RTK、agent-desktop 都在同一个安装树内。
- **Dima 0.1.0-alpha.30**：当轮官方 alpha 通道最新版；官方 release 归档
  经 SHA256 校验后内置，未使用本地源码拼接。
- **Windows 命名管道**：Dima bridge / gateway 在 Windows 使用
  `\\.\pipe\hiq-dim` 与 `\\.\pipe\hiq-gateway-control`，不依赖 Unix socket。
- **Windows 环境启动器**：`HIQ.exe` 负责设置 `PI_BIN`、`HIQ_DIM_*`、
  MCP、XERJ、agent-desktop 路径，再启动 `HIQApp.exe`。
- **内置 100x Engineer Skills**：MIT 许可的 13 个 skill 随 App 安装到
  `~/.agents/skills`，不覆盖用户已有同名 skill。
- **Windows Dima 热更新**：Dima runtime 在版本目录旁安装，切换 `current`
  目录后由下一次 bridge/daemon 启动使用；不再要求 Windows 用户手工替换。
- **HIQ 品牌收口**：安装版名称、窗口标题、更新提示和桌面启动器统一为 HIQ。

## 已知限制

- macOS DMG 只有 `aarch64`（Apple Silicon）版本；没有 Intel DMG。
- macOS 构建使用 ad-hoc 签名，**没有 Apple Developer ID 公证**。首次打开
  可能需要在 Finder 中右键 → 打开，或在系统设置中允许。
- Windows 安装包和 exe **没有代码签名**。SmartScreen 可能显示“未知发布者”；
  请核对 Release 页面提供的 SHA256 后再运行。
- Windows 仅支持 x64。不支持 ARM64、386、Linux、macOS Intel。
- Windows 上 RTK 的 HIQ 接入暂不启用：RTK 包装器是 bash 机制，Windows
  没有对应的执行壳。`rtk.exe` 只随包附带，供后续原生适配。
- 安装包不包含模型 API key。首次启动需要在 Provider 设置中配置可用的
  OpenAI 兼容服务（本机 Magpie、其他中转或模型服务）。
- 100x 内置的是 **skill 套件**，不是 Node 100x CLI。完整 100x 流水线仍需要
  用户安装 Node 22+ 的 `100x` 命令；skill 文本会在找不到 CLI 时提示安装。
- Windows CI 使用 `windows-2022` 原生 MSVC 构建；GUI 行为尚未替代实体
  Windows 机器上的手工验收。

## 验证范围

- 根 Rust 测试
- `harness-cli selftest`
- Orbit 桌面测试
- packaged runtime E2E（Dima daemon、MCP、真实模型、浏览器、记忆、外部 Agent）
- macOS 安装版 `scripts/self-update.sh` 原子替换与重启
- macOS DMG 挂载、签名完整性、文件布局和 SHA256
- Windows `windows-2022` CI：x64 MSVC 构建、portable zip、Inno Setup 安装包

Windows CI 实际运行：
[run 46218586755](https://github.com/ghost-guest/hiq-harness/actions/runs/46218586755)，
`build-windows` 在 25m24s 内完成并上传 `hiq-windows-x64` artifact。

验收命令和实际输出记录在 `docs/HANDOFF.md` 的 0.2.22 收口段。
