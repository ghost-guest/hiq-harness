# HIQ 0.2.24

发布日期：2026-11-29

这个版本修复了会话运行中，队列消息点击“立即发送”只改变本地显示、没有真正
进入会话的问题。macOS Apple Silicon DMG、Windows x64 安装包和免安装 zip
使用同一份 0.2.24 源码构建。

## 下载

| 平台 | 文件 | 说明 |
|---|---|---|
| macOS 13+ / Apple Silicon | `HIQ-0.2.24-aarch64.dmg` | ad-hoc 签名，未公证 |
| Windows 10 1809+ / 11 x64 | `HIQ-0.2.24-x86_64-Setup.exe` | 当前用户安装，无需管理员权限 |
| Windows x64 | `HIQ-0.2.24-x86_64-pc-windows-msvc.zip` | 解压后运行 `HIQ.exe` |

## 校验值

| 文件 | SHA256 |
|---|---|
| `HIQ-0.2.24-aarch64.dmg` | `78aedce6a9344294b85d261ea93af948e3945621e71f4248c19d077b11fe23ed` |
| `HIQ-0.2.24-x86_64-Setup.exe` | `7d0679104890810c3dfcc325e3e1abc6964a64e057246df63111cf421fa0474a` |
| `HIQ-0.2.24-x86_64-pc-windows-msvc.zip` | `114557d03fa50c37e475d900f6545584d247ef9271004fd608b0cece3905952c` |

每个产物旁都有对应的 `.sha256` 文件。下载后先核对：

```bash
# macOS / Linux
shasum -a 256 HIQ-0.2.24-aarch64.dmg

# Windows PowerShell
Get-FileHash -Algorithm SHA256 .\HIQ-0.2.24-x86_64-Setup.exe
```

## 主要内容

- **修复队列“立即发送”**：此前桌面端先清空队列，再按文本重建；但 Dima bridge
  的 `clear_queue` 当时是空实现，原输入一直留在 `session.input.pending`，
  UI 只是看起来变了。现在从 Dima 读取真实 `inputId`，用官方
  `session.input.withdraw` 精确撤回目标，并在同一次调用中以 `steer` 采用原始
  `user` 内容；不再先清空再重建。
- **队列镜像改为事件驱动**：bridge 消费 `input/message`、`input/applied`、
  `input/consumed`、`input/deleted`，`queue_update` 同时携带
  `steeringIds` / `followUpIds`，`pendingMessageCount` 也来自真实队列，不再
  写死为 0。
- **保留原始消息内容**：立即发送沿用 Dima 队列里的完整 `user` 对象，文本、
  图片和运行时块不会在撤回/重提过程中丢失。
- **回归覆盖**：新增真实窗口鼠标事件测试，验证点击按钮不会切走当前会话；
  另用隔离 Dima 会话和真实模型完成 `follow_up -> 精确 withdraw -> steer ->
  被 Dima 消费` 的端到端验证。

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

- Orbit 全量测试：`2428 passed / 0 failed / 5 ignored`
- `RUST_MIN_STACK=16777216 bash scripts/self-update.sh`：6/6 PASS，包含 release
  打包、packaged runtime E2E、原子替换和重启
- packaged runtime E2E：真实模型、Rust/Go 插件、记忆、角色、浏览器、
  Computer Use 状态、外部 Agent、手机网关和自建中继全部 PASS
- 真实模型队列 E2E：队列镜像返回原 `inputId`，精确撤回后返回新 steer
  `inputId`，`queue_update` 将同一消息显示在 steer 车道，随后
  `pendingMessageCount = 0`
- macOS DMG 挂载验证：App 版本 0.2.24、`Applications` 链接存在、
  `codesign --verify --deep --strict` 通过，SHA256 复核通过
- 安装版：`CFBundleShortVersionString = 0.2.24`，`dima-bridge --version`
  输出 `hiq-orbit-dim 0.2.24`
- Windows `windows-2022` CI：x64 MSVC 构建、portable zip、Inno Setup 安装包

Windows CI 实际运行：
[run 46263569278](https://github.com/ghost-guest/hiq-harness/actions/runs/46263569278)，
`21m42s` 内完成并上传 `hiq-windows-x64` artifact。
