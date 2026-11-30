# Windows 支持约定

本文记录 HIQ 在 Windows x64 上的平台约定，以及 0.2.26 针对
[#1](https://github.com/ghost-guest/hiq-harness/issues/1) 和
[#2](https://github.com/ghost-guest/hiq-harness/issues/2) 的实现位置。

## 会话目录

工作区 slug 必须是**单个合法目录名**。规则与 pi 一致：

```text
/Users/me/proj      -> --Users-me-proj--
D:\work\hiq-data    -> --D--work-hiq-data--
\\server\share      -> --server-share--
```

实现：

- `crates/orbit-dim-bridge/src/session_store.rs::workspace_slug`
- `crates/harnessd/src/session.rs::workspace_slug`

先去掉 `\\?\` / `\\?\UNC\` verbatim 前缀，再把 `/`、`\`、`:` 全部替换为
`-`，因此同一工作区不会因为前缀不同而分裂成两个目录。回归测试覆盖
`D:\...`、verbatim 路径和 UNC 路径。

## 外部 Agent

`hiq-capabilities::external_agent::find_binary` 在 Windows 上按
`.exe` → `.cmd` → `.bat` → `.ps1` 的顺序查找，并搜索：

- `PATH`
- `%APPDATA%\npm`
- `%LOCALAPPDATA%\Programs` 及其中每个产品目录
- WinGet Links、Chocolatey
- `~/.pi/agent/bin`、`~/.local/bin`、Volta、Bun

`.cmd` / `.bat` 交给 Rust `Command`（标准库会经过 `cmd.exe`）；只有
`.ps1` 时显式使用 `powershell.exe -NoLogo -NoProfile -NonInteractive
-ExecutionPolicy Bypass -File`。`run.json` 的字段从 `binary` 改为
`program`，并用 `#[serde(alias = "binary")]` 兼容旧任务。

## 控制台窗口

HIQ 是 GUI 子系统，没有自己的控制台。任何 console 子进程都必须加
`CREATE_NO_WINDOW`，否则会闪黑框。统一入口：

- Rust：`hiq_capabilities::hide_console`（sidecar / bridge / MCP）
- Orbit 内部：`orbit_rpc::hide_console`
- Go：`plugins/hiq-beacon` 的 `hideWindow`（`HideWindow` +
  `CreationFlags = 0x08000000`）

覆盖范围包括外部 Agent、Beacon、Dima daemon / cache proxy / named-pipe
bridge、`tasklist` / `taskkill`、agent-desktop、仓库克隆和移动网关。

## 文件名规则

Explorer、worktree 和 bug-report 截图共用一套 Windows 规则：

- 非法字符：`< > : " / \ | ? *` 与控制字符
- 结尾不能是 `.` 或空格
- 保留设备名：`CON`、`PRN`、`AUX`、`NUL`、`COM1-9`、`LPT1-9`
- 长度按 UTF-16 code unit 计算，最多 255

大小写改名（`readme.md` → `README.md`）先改到临时名，再改到目标名；
非 Windows 平台仍拒绝覆盖已存在的文件。

## 通知与提示音

Windows 使用 `tauri-winrt-notification` 发送 WinRT Toast，AUMID 为
`HIQ.Desktop`；便携版没有注册快捷方式时回退到 PowerShell 的已注册
AUMID。提示音使用 `MessageBeep(MB_ICONASTERISK)`。安装器会给开始菜单和
桌面快捷方式写入同一个 `AppUserModelID`。

## 回收站

`platform::trash_path` 在 Windows 上通过 `trash` crate 调用
`IFileOperation`，移动到回收站；Linux 使用 FreeDesktop Trash。失败会返回
错误，不会静默降级成永久删除。macOS 继续使用
`NSFileManager::trashItemAtURL:`。

## Worktree setup 脚本

平台默认值：

| 平台 | 默认脚本 | 解释器 |
|---|---|---|
| macOS / Linux | `.orbit/worktree-setup.sh` | `/bin/sh` |
| Windows | `.orbit/worktree-setup.ps1` | `powershell.exe -File` |

Windows 还接受 `.cmd` / `.bat`（`cmd /C`）和 `.sh`。`.sh` 会查找 Git for
Windows 的 `bash.exe`（`Program Files\Git`、`%LOCALAPPDATA%\Programs\Git`
或 `PATH`）；找不到时返回明确错误，提示改用 `.ps1` / `.cmd`。

## MCP 子进程树

`pi` 在 Windows 上通常是 `.cmd`，直接 `TerminateProcess` 只会杀掉
`cmd.exe`。`mcp/manager.rs::terminate_child` 使用
`taskkill /F /T /PID <pid>` 终止整棵进程树，并隐藏控制台窗口。

## Git 长路径

所有 Git 入口在 Windows 上注入 `-c core.longpaths=true`：
`git::command`、`git_accounts`、`repository_clone`。不修改用户的全局
Git 配置。

## CLI / harnessd

这些 crate 不在 Windows 安装包里，但代码已去掉硬编码 POSIX：

- SOP / shell 工具：Windows 用 `cmd /C`，POSIX 用 `sh -c`
- 本机 IP：连接 UDP socket 让系统选路由，不再调用 `ipconfig`
- 打开浏览器：macOS `open`、Windows `cmd /C start`、Linux `xdg-open`
- 用户目录：`HOME` → `USERPROFILE` → `HOMEDRIVE` + `HOMEPATH`
- Python 插件探测：`python3` → `py -3` → `python`

## CI

`.github/workflows/windows-ci.yml` 在 `windows-latest` 上跑：

```text
cargo test -p orbit-dim-bridge -p hiq-capabilities -p hiq-tools-mcp
cargo test --manifest-path apps/orbit/Cargo.toml -p orbit-rpc
cargo test --manifest-path apps/orbit/Cargo.toml -p orbit-pi --bin orbit-pi
go test ./...   (plugins/hiq-beacon)
```

Windows 发布工作流把这份测试作为 `build-windows` 的 `needs`，测试不过不会
产出安装包。
