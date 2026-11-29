# 桌面底座选型：dima 做内核，桌面层用什么

> 结论先行：**不要从零写桌面。用仓库里的 `apps/orbit`（Rust + GPUI，Apache-2.0）
> 当桌面层，把它的后端从 codewhale 换成 dim（`dim-client`）。**
> 这条路是纯 Rust，不引入 webview/Node/TS，也不需要重写 25.5 万行界面。

## 0. 基线锁定（2026-11-29）

两边都按上游最新 `main` 固定，不再沿用本地旧改动：

| 底座 | commit | 版本 / 时间 | 状态 |
|---|---|---|---|
| dim | `e5007486934c27b9eca62b8684a077c7148834d5` | `0.1.0-alpha.30`，2026-11-28 23:08 +0800 | 官方 `dimcode-darwin-arm64` release 二进制 SHA256 校验通过；`--version` 为 `0.1.0-alpha.30` |
| Orbit | `372d16efe71fb6f733b67aeb032a4ba6b51b8361` | `orbit-pi` / `orbit-rpc` `0.2.21` | 原装源码已覆盖 `apps/orbit`；`cargo build --workspace --locked` 通过 |

dim 本轮不再使用 `/tmp` 源码树；macOS 使用 `vendor/bin/dimcode` 的官方 release
二进制，Windows 由 `scripts/bundle-windows.ps1` 从 npm `dimcode-windows-x64`
拉取同一版本。

本地对 `apps/orbit` 的旧二开已整体移除，替换前备份在
`/tmp/orbit-backup-20261125-205437.tar.gz`（临时文件，不进入仓库）。
Orbit 上游最新版已经重构掉旧版 `crates/orbit-rpc/src/bridge.rs`：
现在协议生命周期在 `client.rs`，事件/命令类型在 `types.rs`，适配点要按新版重新落。

---

## 1. 先确认 dima 能当底座

`arcships/dim`（MIT，Rust）不是只有 TUI，它本来就是「内核 + 多客户端」：

| 入口 | 形态 | 对桌面层的意义 |
|---|---|---|
| App Server | 本机 Unix socket（Windows 命名管道）上的 NDJSON JSON-RPC，协议 v4 | **桌面层要接的就是它**，不是 TUI |
| `dim-client` crate | Rust 公共客户端：`open` / `hello` / `send` / `next` / `rpc` / `typed` + `wire` 事件解析 | 直接加依赖即可，无需逆向协议 |
| ACP | `dima acp` over stdio，协议 v3，接 acpx / Zed / Lody | 能用，但只是子集（v3），拿不到完整会话/模型/用量面 |
| Web workspace | `web/`，Vue 3 + Nuxt UI，`dimcode web` 起本机回环入口 | 现成 UI，但是 TS/CSS，违反「只用 Rust+Go」 |
| UI registry | `ui.open {sessionId, kind, peer, address}`：daemon 主动拨号挂载一个 UI leaf | dim **明确预留了非 TUI 客户端**的挂载点 |

关键证据（源码）：

- `crates/dim-app-server/README.md`：App Server 拥有 v4 执行、审批、模型选择与存储；
  WebSocket 只放 `hello`/`ping`，执行走受保护的本地 socket。
- `crates/dim-client/README.md`：`Client::connect` 只连已存在的 daemon；
  启动 daemon 的宿主用 `open` + `hello` 分开做。
- `crates/dimcode/src/main.rs:107`：同一个二进制带隐藏子命令 `app-server`，
  所以桌面层可以自己拉起后端。
- `docs/design/web-workspace.md`：Web 入口挂 static assets；UI leaf 走 `ui.attach`。

结论：**dim 的集成面是完整的，不需要为了桌面去改 dim。**

---

## 2. 现成能直接拿来用的桌面项目（逐个核过）

| 项目 | 语言 / 渲染 | 许可证 | 状态 | 能不能直接用 |
|---|---|---|---|---|
| **`imrj05/orbit`**（本仓库 `apps/orbit`） | Rust / GPUI，无 webview | Apache-2.0 | 167★，25.5 万行 Rust，macOS/Win/Linux | **能。** 已经是「聊天 + 工具卡 + 审查 + Git + 用量 + 设置」的完整编码 agent 工作台；后端耦合集中在 `PiClient`（12 处非测试引用）和 `session_store`（1 处） |
| `arcships/dim-electron` | Electron + Vue | 私有仓库（GitHub 404） | 未公开 | 不能，而且不是 Rust |
| Zed agent panel | Rust / GPUI | GPLv3 | 9.5 万★ | 不能：它是编辑器，不是独立 agent 桌面；GPL 也不适合直接二开 |
| `dim` 自带 Web workspace | TS/Vue | MIT（同仓库） | 可用 | 能跑，但引入 TS/CSS，且要包 webview |
| Lody / acpx | 闭源 / CLI | - | ACP 客户端 | 不是可二开的桌面底座 |

**没有第二个纯 Rust 的现成 agent 桌面。** Orbit 是唯一符合约束的现成件，
而且已经在这仓库里跑起来了（现在的 `hiq.app` 就是它）。

---

## 3. 如果要从零写：桌面 UI 框架评估

按「纯 Rust + 聊天界面（流式 markdown / 代码高亮 / 工具卡 / 虚拟列表）」打分：

| 框架 | 许可证 | 星 | 纯 Rust | 聊天界面适配 | 判断 |
|---|---|---:|---|---|---|
| **GPUI**（Zed）+ `gpui-kit`/`gpui-component` | Apache-2.0 | 21.3k（kit） | 是 | `examples/stream-markdown`、`dock`、`table`、`markdown` 全有 | **新建时的第一选择**；但 gpui-kit 0.11 锁 `gpui-pre = 0.3.14`，和 Orbit vendored 的 gpui 0.2.2 不兼容 |
| egui / eframe | Apache-2.0 | 32.5k | 是 | 即时模式，聊天/长列表要自己堆；`egui_commonmark` 可用 | 做工具面板快，做精致聊天界面费劲 |
| iced | MIT | 32.1k | 是 | Elm 架构，组件少，虚拟列表/富文本要自己写 | 次选 |
| Tauri 2 | Apache-2.0 | 113k | 否（webview + HTML/CSS/JS） | 前端生态最好 | **违反 Rust+Go 约束** |
| Dioxus desktop | Apache-2.0 | 39.9k | 否（webview） | 同上 | 违反约束 |
| Slint | GPLv3 / 商业 | 24.7k | 半（`.slint` DSL） | 嵌入式风格，聊天控件缺 | 许可证 + 第三种 DSL，排除 |
| Floem | MIT | 4.3k | 是 | 生态小 | 备选 |
| Makepad | MIT | 7.6k | 是 | DSL 宏，生态小 | 备选 |
| Xilem | Apache-2.0 | 5.6k | 是 | 实验性 | 排除 |

判断标准就三条：**纯 Rust**（不引 webview/TS）、**有流式 markdown + 工具卡**、
**许可证可二开**。三条同时满足且成熟的只有 GPUI 系；而 GPUI 系里已经有 Orbit
这栋盖好的楼，没有理由再打地基。

---

## 4. 推荐架构

```
┌──────────────────────────────┐
│ orbit-pi（GPUI，25.5 万行）   │  界面：聊天/工具卡/审查/Git/用量/设置
└──────────────┬───────────────┘
               │ PiClient 公开接口（12 处非测试引用）
┌──────────────▼───────────────┐
│ orbit-dim（新 crate，纯 Rust）│  适配层：命令/事件/会话/用量映射
└──────────────┬───────────────┘
               │ dim-client（官方 Rust 客户端，v4 NDJSON）
┌──────────────▼───────────────┐
│ dim app-server（dim 内核）    │  执行/审批/模型/插件/MCP/持久化
└──────────────────────────────┘
```

为什么把适配放在 `PiClient` 这一层，而不是改 UI：

- UI 只认 `PiClient` 的公开接口和 `Event`/`CommandBody` 类型。
- 上游最新版没有独立 `bridge.rs`；进程/JSONL 生命周期在
  `crates/orbit-rpc/src/client.rs`（1465 行），`Event`/`CommandBody` 在
  `types.rs`（2424 行）。dim 适配应新增 `orbit-dim` crate，保持这两个类型的
  对外形状，避免改 25.5 万行 UI。
- 改动面可枚举：会话列表/新建/恢复、prompt 流、工具事件、审批、取消/插话、
  模型目录、用量。其余页面（Git、Review、Skills、Plugins、外观）与后端无关。

实测改动面（本仓库当前代码）：

| 位置 | 规模 | 说明 |
|---|---|---|
| `apps/orbit/crates/orbit-rpc/src/client.rs` | 1465 行 | 进程生命周期 + JSONL 读取/路由；dim 适配的落点 |
| `apps/orbit/crates/orbit-rpc/src/types.rs` | 2424 行 | `Event` / `CommandBody` / `SessionState` 等公开类型 |
| `PiClient` 非测试引用 | 12 处 | 构造/取 pid/存活判断/发命令，接口形状不变 |
| `session_store` 引用 | 1 处 | 现在读 `~/.pi` 会话目录；P3 换 dim 的 store |
| `orbit-pi` 界面代码 | 25.5 万行 | **不动** |

工具链：dim 锁 `1.100.0`，本机已装且是当前 active；Orbit 没有 toolchain 文件，
两者同一个编译器，不需要双工具链。

### 分阶段

| 阶段 | 内容 | 验收 |
|---|---|---|
| P0 | 本机构建 dim；`dimcode app-server --unix ...` 起 daemon；`dim-client` `hello` 通过；把 Magpie 配成 OpenAI 兼容 provider | 构建 + App Server 冒烟已通过；还差真实模型一轮对话 |
| P1 | `orbit-dim`：spawn/attach daemon、`hello` 能力协商、session new/list/resume、prompt 流、工具事件、审批、cancel/steer | Orbit 里能完成一次「读目录 + 总结」并看到工具卡 |
| P2 | 用量/上下文/模型目录映射；composer 的模型与 thinking 档位接 dim catalog | 用量页数字来自 dim 的 `model/usage` |
| P3 | 会话持久化对齐（dim 自己的 store，不再读 `~/.pi`）；resume/fork/branch | 重启后能恢复会话 |
| P4 | 打包 `hiq.app`（沿用现有 bundle 脚本），Go 插件层按需保留 | 双击可用 |

### 风险与对策

- **dim 还是 alpha，协议 v4 会动**：固定 commit，`dim-client` 用 path 依赖并锁版本；
  不让 UI 直接碰 JSON。
- **UI leaf vs 普通客户端**：P1 先做普通客户端连接（最简单）；
  只有需要 daemon 主动挂载多界面时才用 `ui.open`。
- **ACP 不要当主通道**：v3 子集，拿不到模型目录/用量/会话管理。
- **gpui-kit 不要混进 Orbit**：它锁 gpui-pre 0.3.14，Orbit 是 vendored gpui 0.2.2；
  除非整体升级 GPUI，否则不引入。
- **许可证**：dim MIT、Orbit Apache-2.0、GPUI Apache-2.0，兼容。

---

## 5. 一句话回答

**底座用 dima（不动它），桌面层用 `apps/orbit`（GPUI，纯 Rust），
中间只写一个 `orbit-dim` 适配 crate。** 从零写桌面是下策：
纯 Rust 里没有第二个达到 Orbit 成熟度的聊天工作台。
