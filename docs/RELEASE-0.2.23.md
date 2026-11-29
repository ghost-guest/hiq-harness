# HIQ 0.2.23

发布日期：2026-11-29

这个版本修复了桌面端用量统计读错数据库、截图没有传给 Agent，以及部分输入框
无法直接删除文字的问题。macOS Apple Silicon DMG、Windows x64 安装包和免安装
zip 使用同一份 0.2.23 源码构建。

## 下载

| 平台 | 文件 | 说明 |
|---|---|---|
| macOS 13+ / Apple Silicon | `HIQ-0.2.23-aarch64.dmg` | ad-hoc 签名，未公证 |
| Windows 10 1809+ / 11 x64 | `HIQ-0.2.23-x86_64-Setup.exe` | 当前用户安装，无需管理员权限 |
| Windows x64 | `HIQ-0.2.23-x86_64-pc-windows-msvc.zip` | 解压后运行 `HIQ.exe` |

## 校验值

| 文件 | SHA256 |
|---|---|
| `HIQ-0.2.23-aarch64.dmg` | `f216750530b2c82ac4b484b238d8ae5db01a9ed9dca114c333761bf1b7e738a6` |
| `HIQ-0.2.23-x86_64-Setup.exe` | `f0b83871c7886785c4a8cd3576eebc504454c95c0736b766c6bbe4e4aa649025` |
| `HIQ-0.2.23-x86_64-pc-windows-msvc.zip` | `31ec660e1e47e20e6ebc7b9e37d2e5e8fceaf57d96206a0170bf227d41119f5e` |

每个产物旁都有对应的 `.sha256` 文件。下载后先核对：

```bash
# macOS / Linux
shasum -a 256 HIQ-0.2.23-aarch64.dmg

# Windows PowerShell
Get-FileHash -Algorithm SHA256 .\HIQ-0.2.23-x86_64-Setup.exe
```

## 主要内容

- **修复用量页读取旧 Dima 数据库**：macOS 和 Windows 的 Dima 数据目录现在
  由 `hiq-capabilities` 统一解析，优先读取 HIQ 自己的运行数据；桌面用量页
  不再只看 `~/Library/Application Support/Dima` 的旧库。
- **修复截图未传入 Agent**：桌面端附加的截图会随请求进入 Agent 上下文，
  不再出现“看不到截图”的回复。
- **修复输入框删除失效**：macOS/Linux 桌面输入框的 Backspace/Delete
  可以直接删除选区或前一个字符，不需要先输入空格。
- **版本与发布链路**：`orbit-pi`、`orbit-rpc`、`orbit-dim-bridge` 和
  `hiq-desktop-launcher` 统一为 0.2.23，DMG 和 Windows CI 使用同一版本号。

## 已知限制

- macOS DMG 只有 `aarch64`（Apple Silicon）版本；没有 Intel DMG。
- macOS 构建使用 ad-hoc 签名，**没有 Apple Developer ID 公证**。首次打开
  可能需要在 Finder 中右键 → 打开，或在系统设置中允许。
- Windows 安装包和 exe **没有代码签名**。SmartScreen 可能显示“未知发布者”；
  请核对 Release 页面提供的 SHA256 后再运行。
- Windows 仅支持 x64。不支持 ARM64、386、Linux、macOS Intel。
- 安装包不包含模型 API key。首次启动需要在 Provider 设置中配置可用的
  OpenAI 兼容服务。
- Windows CI 使用 `windows-2022` 原生 MSVC 构建；GUI 行为尚未替代实体
  Windows 机器上的手工验收。

## 验证范围

- 根能力层、Dima bridge、desktop launcher 测试：`23 + 7 + 20 passed`
- Orbit 全量测试：`2426 passed / 0 failed / 5 ignored`
- `RUST_MIN_STACK=16777216 bash scripts/self-update.sh`：6/6 PASS
- packaged runtime E2E：Dima daemon、MCP、真实模型、浏览器、记忆、外部 Agent
  全部 PASS
- macOS 安装版原子替换并重启；安装版
  `CFBundleShortVersionString = 0.2.23`
- macOS DMG 挂载验证：App 版本 0.2.23、`Applications` 链接存在、
  `codesign --verify --deep --strict` 通过
- 实际打开 HIQ 用量页，北京时间当日数据已正常显示；页面统计到 300 次请求、
  42.7M Token、2 个会话，缓存命中率 99.9%
- Windows `windows-2022` CI：x64 MSVC 构建、portable zip、Inno Setup 安装包

Windows CI 实际运行：
[run 46244729855](https://github.com/ghost-guest/hiq-harness/actions/runs/46244729855)，
`25m10s` 内完成并上传 `hiq-windows-x64` artifact。
