# HIQ 0.2.26

发布日期：2026-11-30

这个版本修复 GitHub Issue
[#1](https://github.com/ghost-guest/hiq-harness/issues/1) 和
[#2](https://github.com/ghost-guest/hiq-harness/issues/2)：
Windows 工作区 slug、外部 Agent `.cmd`、控制台黑框、文件名校验、通知、
回收站、worktree 脚本、MCP 进程树、Git 长路径和 Windows CI。macOS 与
Windows 产物使用同一份 0.2.26 源码构建。

## 下载

| 平台 | 文件 | 说明 |
|---|---|---|
| macOS 13+ / Apple Silicon | `HIQ-0.2.26-aarch64.dmg` | ad-hoc 签名，未公证 |
| Windows 10 1809+ / 11 x64 | `HIQ-0.2.26-x86_64-Setup.exe` | 当前用户安装，无需管理员权限 |
| Windows x64 | `HIQ-0.2.26-x86_64-pc-windows-msvc.zip` | 解压后运行 `HIQ.exe` |

## 校验值

| 文件 | SHA256 |
|---|---|
| `HIQ-0.2.26-aarch64.dmg` | `ea4fb6f4a31c1197e1466aa75a6616409b6dc2c4c890b185c36397dfc2c97d3f` |
| `HIQ-0.2.26-x86_64-Setup.exe` | `d4a9e67fd31162fee58365257912ec75f0d54ae8331df139026800d34210aabc` |
| `HIQ-0.2.26-x86_64-pc-windows-msvc.zip` | `b422d62fa5dff1af3bbd8bfbb8efc5c52309f534860b9598579ba8c7c69a1ee2` |

每个产物旁都有对应的 `.sha256` 文件。下载后先核对：

```bash
# macOS / Linux
shasum -a 256 HIQ-0.2.26-aarch64.dmg

# Windows PowerShell
Get-FileHash -Algorithm SHA256 .\HIQ-0.2.26-x86_64-Setup.exe
```

## 主要内容

- **Issue #1**：`workspace_slug` 去掉 verbatim 前缀，并把 `/`、`\`、`:`
  统一替换为 `-`。`D:\work\hiq-data` 现在落到
  `sessions\--D--work-hiq-data--`，不再触发 os error 123。bridge 和
  harnessd 两处实现都有回归测试。
- **外部 Agent**：Windows 按 `.exe` → `.cmd` → `.bat` → `.ps1` 查找，
  覆盖 `%APPDATA%\npm`、WinGet、Chocolatey、Volta、Bun、pi managed
  install；`.ps1` 通过 `powershell -File` 启动。
- **控制台窗口**：所有 sidecar / bridge / MCP / taskkill 子进程统一加
  `CREATE_NO_WINDOW`，Go beacon 使用 `HideWindow`。
- **文件名校验**：Explorer、worktree、bug-report 共用 Windows 非法字符、
  保留设备名、结尾点/空格和 UTF-16 长度规则；支持只改大小写的重命名。
- **通知与提示音**：Windows 使用 WinRT Toast（AUMID `HIQ.Desktop`）和
  `MessageBeep`。
- **回收站**：Windows 通过 `IFileOperation`、Linux 通过 FreeDesktop Trash
  删除；失败返回错误，不再静默永久删除。
- **Worktree setup**：Windows 默认 `.orbit/worktree-setup.ps1`，同时支持
  `.cmd` / `.bat` 和 Git for Windows 的 `.sh`。
- **MCP 进程树**：`taskkill /F /T /PID` 终止 `pi.cmd` 下面的
  `cmd.exe` / `node.exe` 整棵树。
- **Git 长路径**：所有 Git 入口注入 `-c core.longpaths=true`。
- **工具描述**：`desktop_press` 按平台说明主修饰键（cmd / ctrl）。
- **CLI / harnessd**：Windows 使用 `cmd /C`、`USERPROFILE`、`py -3`；
  本机 IP 不再调用 macOS 的 `ipconfig getifaddr`。
- **CI**：新增 `windows-ci.yml`，Windows 发布工作流以它作为构建前置门禁。

详细平台约定见
[`WINDOWS-SUPPORT.md`](https://github.com/ghost-guest/hiq-harness/blob/main/docs/WINDOWS-SUPPORT.md)。

## 验证范围

- `cargo test`：全部通过。
- `cargo run -p harness-cli -- selftest`：全部通过。
- Orbit 桌面测试：`2429 passed / 0 failed / 5 ignored`。
- orbit-rpc：`75 passed / 0 failed`，另含 live pi / fake ssh 集成测试。
- `cargo test -p orbit-dim-bridge -p hiq-capabilities -p hiq-tools-mcp`：通过。
- `go test ./...`（`plugins/hiq-beacon`）：通过。
- Windows 交叉编译检查（`x86_64-pc-windows-gnu`）：
  `orbit-pi`、`orbit-rpc`、`orbit-dim-bridge`、`hiq-capabilities`、
  `hiq-tools-mcp`、`hiq-external-runner`、`hiq-desktop-launcher`、
  `harnessd`、`harness-cli` 全部通过，包含测试目标。
- `RUST_MIN_STACK=16777216 bash scripts/self-update.sh`：6/6 PASS，
  包含 release 打包、Beacon smoke、packaged capability E2E、手机网关、
  自建中继、真实模型 Beacon E2E、原子替换和重启。
- 安装版：`CFBundleShortVersionString = 0.2.26`，
  `dima-bridge --version = hiq-orbit-dim 0.2.26`，
  `hiq-beacon --version = 0.2.26 (agent-beacon 1.3.68)`，
  `codesign --verify --deep --strict` 通过。
- DMG 挂载验证：版本 0.2.26、`Applications` 链接存在、完整资源存在、
  codesign 完整性通过，SHA256 复核通过。
- Windows compatibility CI：kernel、orbit-rpc、orbit-pi 桌面测试和
  Beacon Go 测试全部通过。
- Windows 安装包与免安装包由 0.2.26 tag 的 Windows release 工作流构建；
  内嵌 SHA256 复核通过，免安装 ZIP 解压测试无错误。

## 已知限制

- macOS DMG 只有 `aarch64`（Apple Silicon）版本；没有 Intel DMG。
- macOS 构建使用 ad-hoc 签名，**没有 Apple Developer ID 公证**。首次打开
  可能需要在 Finder 中右键 → 打开，或在系统设置中允许。
- Windows 安装包和 exe **没有代码签名**。SmartScreen 可能显示“未知发布者”；
  请核对 Release 页面提供的 SHA256 后再运行。
- Windows 仅支持 x64。不支持 ARM64、386、Linux、macOS Intel。Windows 10
  22H2 Build 19045 在支持范围内。
- Windows 的 RTK 命令过滤仍不启用（依赖 bash 包装器）。
- 安装包不包含模型 API key。首次启动需要在 Provider 设置中配置可用的
  OpenAI 兼容服务。
