# NSH（Native Shell）能否重构 HIQ：评估结论

> 2026-11-27。结论：**不能做「一比一原样重构」**。
> 本文只做评估，不改主仓架构。依据是实际拉取的 `longbridge/nsh@main`
> （`Cargo.toml` 版本 0.7.2，2026-11-27）与 `nsh.dev` 官方文档。

## 1. 事实

| 项 | NSH | HIQ / Orbit |
|---|---|---|
| 仓库 | `github.com/longbridge/nsh` | `apps/orbit`（上游 `imrj05/orbit`） |
| 版本 | 0.7.2（2026-11-27 发布） | orbit-pi / orbit-rpc 0.2.21 |
| License | Cargo.toml 写 Apache-2.0（GitHub API 识别为 NOASSERTION） | 见上游 |
| 语言 | Rust + TSX（也可纯 Rust） | Rust + Go |
| 最低 Rust | 1.97（`Cargo.toml:12`） | 见 `apps/orbit/Cargo.toml` |
| 最低 macOS | 14（`README.md:49`） | 13.0（`scripts/bundle-macos.sh:213`） |
| 桌面绘制 | 独立 App 用 AppKit；嵌入用 GPUI 后端 | GPUI 自绘 |
| GPUI 依赖 | `gpui-fast 0.1.19`（`crates/gpui/Cargo.toml:55`） | `gpui 0.2.2`（`apps/orbit/crates/orbit-pi/Cargo.toml:30`） |

UI 规模：`apps/orbit/crates/orbit-pi/src` 共 **285 个 .rs 文件、256,979 行**。

## 2. 为什么不能「一比一原样重构」

### 2.1 GPUI 不是同一套 crate

NSH 的 GPUI 后端依赖 `gpui-fast`（package rename），Orbit 依赖 zed 的 `gpui`
0.2.2。两者是**不同的 crate、不同的类型系统**，`nsh_platform_gpui::AppView`
无法直接放进 Orbit 的 `Entity<V>` 元素树。要做到「嵌入」，只能把 Orbit
整体切到 `gpui-fast`，这不是换依赖，是换 UI 运行时。

### 2.2 独立桌面后端不是 GPUI 自绘

NSH 独立 App 在 macOS 用 AppKit 原生视图（`README.md:49`），Orbit 是 GPUI
自绘。字体排版、动画曲线、滚动、选区、拖拽、命中测试都来自不同实现，
**不可能保证像素级一致**。

### 2.3 NSH 自己的 GPUI 后端就有一批绘制差异

官方 `nsh.dev/docs/gpui.md` 的 Differences 明确列出：

- `filter: blur()`、`backdropFilter`、`mixBlendMode` **不绘制**；
- 半透明是按颜色而不是按组，重叠子节点会互相透出；
- 圆角裁剪只裁背景和图片，文字/边框/视频/原生组件仍按矩形裁；
- Canvas 文字是近似（`maxWidth` 缩字号而不是压窄、渐变单色、阴影不模糊）；
- macOS/Windows 上视频是占位图并报 `onError`；
- 无障碍走 AccessKit，自定义动作和右键菜单动作尚未传递。

Orbit 当前界面大量使用毛玻璃、阴影、圆角裁剪和自绘动画，这些差异会直接
改变视觉与交互，不是「原样」。

### 2.4 语言边界

NSH 支持「整个 App 用 Rust 写」（`README.md:31`），所以纯 Rust 方案**不违反**
Rust+Go 硬约束；但那是用 NSH 的元素/样式/响应式模型**重写** 25.7 万行 UI，
不是把 Orbit 原样搬过去。TSX 方案则会引入第三种语言，直接违反项目约束。

### 2.5 平台基线

NSH 要求 macOS 14，HIQ 当前最低 13.0。迁移等于主动放弃 macOS 13 用户，
需要用户明确同意。

## 3. 可行性分档

| 方案 | 内容 | 是否「一比一」 | 代价 |
|---|---|---|---|
| A 保持 Orbit/GPUI | 继续现有主线 | 是（现状） | 0 |
| B NSH PoC 分支 | 纯 Rust 做 1 个聊天页 + 1 个设置页 | 否 | 1~2 周，可回退 |
| C 全面迁 TSX | NSH 主推路线 | 否 | 违反 Rust+Go，需用户改约束 |
| D 纯 Rust 全面重写 | NSH 元素重写全部 UI | 否 | 数月起，等于重做桌面端 |

## 4. 建议

**推荐 A，保留 Orbit/GPUI 主线。**
若确实想要 NSH 的多端能力，先做 **B**：独立分支、独立目录，不动主仓，
只验证「1 个聊天页 + 1 个设置页」的视觉、输入法、滚动、性能和打包，
用实测数据再决定是否值得 D。

按用户要求：**不能一比一就不动主仓，先确认后再开工。**

## 5. 未验证

- 未克隆 NSH 源码跑 hello world / 真实窗口；
- 未验证纯 Rust App 在 macOS 14 的实际观感；
- 未验证 `gpui-fast` 与 Orbit 是否存在任何兼容层；
- 未验证 NSH 打包产物的体积、启动时间、签名/公证流程。
