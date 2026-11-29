# HIQ 治理方法论：信任、证据、routine 与坏模式 lint

本文记录 HIQ 在“信任阶梯 / 证据门禁 / 例行任务 / 坏模式拦截”上的开源调研与取舍。
原则不是“看起来像”，而是：**先找到别人已经跑通的实现，再按 HIQ 的 Rust + Go
进程边界适配**。没有找到可复用实现的地方，明确标成“HIQ 自有约束”，不伪装成上游。

调研时间：2026-11-29。所有候选都从本地 clone 的源码读取，许可证从仓库根
`LICENSE` / `COPYING` 读取，不按 README 猜。

## 1. 问题拆成四个可验证能力

| 能力 | 必须回答的问题 | 不能接受的替代 |
|---|---|---|
| 信任阶梯 | 哪类任务可以自动做到哪一级？谁批准？何时降级？ | 用全局“信任分”代替按任务类分级 |
| 证据门禁 | 完成声明是否绑定当前 revision、命令、环境、结果和跳过项？ | “我跑过了”“测试应该没问题” |
| routine | 定时任务是否有最小间隔、L6 前置、历史与失败可见？ | 让模型无限频率地自我唤醒 |
| 坏模式 lint | 新代码是否把临时补丁、吞错、无证据完成重新带回来？ | 只靠 code review 记忆 |

## 2. 候选矩阵（11 个外部项目 + HIQ 现状）

| # | 项目 / commit | 许可证 | 直接可复用的机制 | 关键源码位置 | 结论 |
|---|---|---|---|---|---|
| 1 | `depie99/Agent-Trust-Ladder` `d6239d1` | MIT | L0–L7 分级、九问晋升门禁、降级触发器、保守任务类模板 | `skills/atl-trust/references/ladder.md:3-48`；`skills/atl-verify/SKILL.md:32-79`；`skills/atl-frame/references/evidence.md:19-78` | **采用为主干**。它是唯一把“能力等级、证据、人工批准、过期/降级”写成同一套可执行规则的项目 |
| 2 | `liza-studio/skillmem` `950de58` | Apache-2.0 | 技能正文哈希、元数据变更不撤信任、批准绑定“主人刚读过的内容” | `docs/TZ-provenance-trust.md:28-35`；`skillmem/storage.py:791-799`；`skillmem/storage.py:1307-1351` | **采用哈希语义**。HIQ 只哈希 `title + body`，frontmatter 的 description/model/tools 变化不失效 |
| 3 | `aibuild-lab/skills-guard` `00075dc` | MIT | 来源级 `trusted / review_required / blocked` 矩阵；阻断源优先于扫描结果 | `skill_vault/trust_matrix.py:36-115` | **采用分层思路**。HIQ 的 `origin + owner approval` 保留来源，但不把“可信来源”自动升级为“已批准” |
| 4 | `AxoraSecurity/agentguard` `895281e` | MIT | 信任记录按 source/version/hash 查找；过期、hash 变化、撤销自动降级 | `src/registry/index.ts:79-155` | **采用失效条件**。HIQ 不做完整注册中心，只保留 hash、时间、撤销三个最小字段 |
| 5 | `therandomsecurityguy/signet` `bbfcc77` | BSD-3-Clause | 逻辑身份与发布快照分离、签名/摘要、append-only 治理事件、verify-before-load | `README.md:12-48`、`README.md:71-95`、`README.md:111-155` | **借鉴治理模型，不整体引入**。个人本地 harness 不需要 Merkle 日志/签名基础设施；引入会超出当前范围 |
| 6 | `w01fb0ss/PiBot` `e4e239f` | Apache-2.0 | 五字段 cron 校验、时区校验、最小间隔枚举、跨午夜/时钟跳变检查 | `packages/scheduler/src/time/cron.ts:59-113`；`docs/guide/en/07-routines-and-todos.md:30-86` | **采用 routine 校验思路**。HIQ 只做 60 分钟下限和 32 KiB prompt，不复制完整调度器 |
| 7 | `shoodoow/kuru` `3e41cf1` | MIT | routine 作为 worker 运行、每轮 notes、上一轮结果摘要、容量不足时重试 | `apps/core/src/routines/routine-worker.ts:1-90` | **采用“每轮独立上下文 + 历史摘要”**。HIQ 把历史交给 Dima `schedule.history`，不新造 worker 框架 |
| 8 | `tdwhere123/do-it` `412d6a4` | MIT | 只扫描新增行；注释纪律 + 反模式族；`write-quality-lint-allow` 带理由豁免；证据观察器记录命令/输出摘要 | `plugins/do-it/hooks/write-quality-lint.sh:1-209`；`plugins/do-it/hooks/evidence-observer.sh:1-153`；`skills/do-it/do-it-verify/SKILL.md:6-57` | **采用为 lint/证据底座**。HIQ 用 Rust `xtask lint` 实现新增行扫描，不引入 shell hook |
| 9 | `huiliyi37/Tianshu-harness` `2d0b22e` | Apache-2.0 | 证据义务状态机：claim → required action → attempted → satisfied/blocked；稳定 ID；失败升级 | `src/agent/evidence-obligation.ts:25-163`；`src/tools/verification-command.ts:36-86` | **采用“claim 必须绑定动作”**。HIQ 先落 ledger 与 verdict，后续可把 open obligation 接入回合结束门禁 |
| 10 | `Jia-Ethan/pavedpath-code` `97a319f` | MIT | 先定义本地问题，再搜 GitHub issue/PR/code/release，按 fit 而非 star 排序，最后本地验证 | `SKILL.md:8-37`、`SKILL.md:65-103`、`SKILL.md:105-123` | **采用为调研流程**。本文的候选筛选和“为什么不用”就是按这套证据标准写的 |
| 11 | `arcships/dim` `819df3e` | MIT | `schedule` 文档边界校验、32 KiB prompt、revision 乐观写、历史倒序、60 分钟默认运行上限 | `crates/dim-agent-scheduler/src/document.rs:17-59,292-360`；`methods.rs:600-624,957-993,1103-1123`；`runs.rs:45-92`；`dim-app-server/src/protocol.rs:307-313` | **采用为 runtime**。HIQ 只加信任前置和 60 分钟下限，不重写调度器 |
| 12 | HIQ 现有 `hiq-capabilities` | 本项目 | 角色、记忆、外部 Agent、手机中继、RTK/XERJ 进程边界 | `crates/hiq-capabilities/src/*`；`crates/orbit-dim-bridge/src/main.rs` | **保留并接缝**。治理能力不侵入既有能力中心，单独 Settings 页面 |

## 3. 为什么选这套组合，而不是单抄一个项目

### 3.1 信任阶梯选 Agent Trust Ladder

它把“自动化的资格”拆成 **按任务类、按仓库、按证据** 三件事，正好解决
“一个项目里文档可以自动合并，但鉴权代码不能”的问题。HIQ 原样保留：

- L0–L7 的语义和九问；
- `docs_and_examples` L5、`isolated_refactors` L4、`feature_work` L3、
  `migrations` L2、`auth_payments_privacy` L2、`production_ops` L1 的保守起点；
- 逐级晋升、L6 自动化确认、降级必须写原因。

没有选“全局信任分”：它无法表达同一仓库里不同风险面的差异，也无法解释
“为什么这次可以自动、上次不可以”。

### 3.2 技能信任选 skillmem 的正文哈希

HIQ 的技能文件是 Markdown + frontmatter。若哈希整个文件，只改
`description`、`model`、`tools` 就会撤销主人已经批准的技能，导致误报。
`skillmem` 的规则是：**title/body 变化才撤销，纯 metadata 变化保留**。
HIQ 在 `trust.rs` 中用同样的 `title + body` JSON 帧计算 SHA-256。

没有选“按文件 mtime 判断”：mtime 会被 checkout、同步盘、格式化工具改掉，
不能代表内容变化。

### 3.3 来源信任选 skills-guard + agentguard，而不是 signet 全量

`skills-guard` 的 `blocked > trusted > review_required` 分层和
`agentguard` 的 hash/version/expiry/revoked 失效条件，正好覆盖 HIQ 需要的
“来源、内容、时间、撤销”。`signet` 的签名、Merkle 日志、SHACL 验证更强，
但它假设有一个注册中心和多租户发布流程；HIQ 是单机个人 harness，引入后
维护成本大于收益。

因此 HIQ 的取舍是：**采用 signet 的 verify-before-load 和 append-only 思想，
不采用它的基础设施**。这不是“退而求其次”，而是按部署边界选择匹配的层。

### 3.4 routine 选 PiBot 校验 + kuru 运行语义 + Dima runtime

- PiBot 的 `validateCron` 证明：最小间隔不能只看字段差，还要枚举跨小时、
  跨午夜和时钟跳变。HIQ 目前只开放 `every_minutes >= 60` 和标准五字段
  cron，并在保存前用 `croner` 校验；
- kuru 证明：routine 每轮要有独立 notes、上一轮结果和容量重试，不能把
  “定时”当成“同一个聊天里再发一句”；
- Dima 已经提供 `schedule.save/list/history/run_now` 和 revision 乐观写。
  HIQ 不重写，只在桥接层加 L6 前置和 60 分钟下限。

没有选 PiBot 的完整触发器体系（文件夹、日历、连接器）：当前 HIQ 的 routine
只解决“定时让 Agent 做一件事”，先把最小闭环做对。

### 3.5 坏模式 lint 选 do-it 的新增行模型

`do-it` 的关键不是规则多，而是：

1. 只扫描 **新增行**，不要求一次清理历史债；
2. 每个族可单独豁免，但豁免必须带理由；
3. 秘密泄露不可豁免；
4. 证据观察器把命令、退出码、输出摘要落成事件。

HIQ 在 `crates/xtask/src/lint.rs` 中实现了同一形状的 Rust 版：
`git diff -U0 HEAD` + 未跟踪源码，跳过 `tests/`、`#[cfg(test)]` 和 vendored
目录；支持 `write-quality-lint-allow: <family> — <reason>`。

当前四类新增坏模式：

- `comment-excuse`：TODO/FIXME/workaround/for now/hack，以及“先这样/临时方案/绕过去”；
- `error-swallow`：在 `read_to_string/parse/output/status/wait/join/...` 后用
  `unwrap_or_default()` 吞错；
- `is-some-unwrap`：`is_some()` 后紧跟 `unwrap()`；
- `ignored-process-result`：对进程 `join/wait/kill` 用 `let _ =` 丢弃结果。

### 3.6 证据门禁选 Tianshu 的 obligation 模型

Tianshu 把“模型说完成”拆成可关闭的义务：claim 有稳定 ID，必须绑定动作，
失败会升级，`blocked` 不等于 `satisfied`。HIQ 当前先落最小版本：

- `.trust/ledger.md` 记录 claim、commands、environment、result、skipped、revision、verdict；
- verdict 只允许 `verified-local / review-required / blocked / incomplete`；
- 没有 commands/environment/result/revision 的证据直接拒绝写入。

尚未做的部分（明确列为下一道门）：把 open obligation 接到回合结束，
没有证据时不允许 UI 显示“完成”，以及自动合并前强制 verifier 证据。

### 3.7 调研流程选 PavedPath

PavedPath 的流程是“先定义本地问题 → 搜 issue/PR/code/release → 按 fit 排序 →
本地验证 → 证据弱就明说”。这比“先找几个 star 高的项目”更可靠。本文的
候选表、反方案和“未采用原因”都按这个标准写。

## 4. 反方案与拒绝理由

| 方案 | 为什么不选 |
|---|---|
| 全局单一信任等级 | 无法区分文档、迁移、鉴权、生产运维的风险面；会导致“一次信任，处处自动” |
| 只靠 Magpie/cc-switch 的私有字段 | 违反“不依赖中转特殊能力”；换上游就失效 |
| 只按文件 mtime 判断技能变化 | checkout/格式化/同步盘会误撤销；不能证明正文没变 |
| 引入 Signet 全套签名/透明日志 | 需要注册中心和密钥运维，超出单机个人 harness 的当前边界 |
| 用 shell hook 实现 lint | 违反 Rust + Go 语言边界；HIQ 已有 Rust `xtask` |
| routine 允许任意 cron | 会产生高频自我唤醒和费用/资源风险；先设 60 分钟下限 |
| 没有证据也让 UI 显示完成 | 直接违反 Tianshu/do-it/Trust Ladder 的共同结论：声明不等于证据 |

## 5. 落地映射

| HIQ 位置 | 采用的规则 |
|---|---|
| `crates/hiq-capabilities/src/trust.rs` | L0–L7、九问、逐级晋升、L6 确认、ledger、技能正文哈希 |
| `crates/orbit-dim-bridge/src/main.rs` | `trust.*`、`routine.*` RPC；routine 的 60 分钟下限和 L6 前置 |
| `apps/orbit/crates/orbit-pi/src/app/governance_ui.rs` | Settings → Trust Ladder / Routines 两个独立页面 |
| `crates/hiq-capabilities/src/persona.rs` | 内置“幕僚长”角色，只安装不覆盖，不抢默认角色 |
| `crates/hiq-capabilities/src/session_context.rs` | 新建会话统一加载角色 + 记忆索引，并确保内置角色已安装 |
| `crates/xtask/src/lint.rs` | 新增行坏模式扫描 + 带理由豁免 |
| `scripts/self-update.sh` | 源码通过后仍必须打包、packaged E2E、原子安装并重启 |

## 6. 尚未关闭的治理缺口

以下不是“已完成”，不能在汇报里写成已完成：

1. **回合结束证据门禁**：目前证据是手动/桥接写入 ledger，尚未在每次完成回复前
   自动检查 command/output/artifact/screenshot/link。
2. **自动合并**：只有 L6 任务类和 ledger 底座，尚未实现“干净 verifier 会话 +
   随机测试 + 当前 revision 绑定 + 人工否决窗口”的完整流水线。
3. **纠正回流 UI**：用户纠正一次后，尚未提供“写进技能 / 写进记忆 / 加 lint /
   改仓库规则”的一键入口。
4. **routine 的完整触发器**：当前只有时间触发；文件夹、日历、连接器未接。
5. **UI 文案 i18n**：Trust/Routines 页面正文仍有硬编码中文，key 已同步但正文
   尚未全部走 `tr!`。

这些缺口按“先有证据，再自动化”的顺序关闭；在关闭前，默认保留人工审批。

## 7. 2026-11-29 追加：开发闭环原则

主人确认以下五条与前面的治理规则同级。它们约束 HIQ 自己的开发方式，不只是
产品功能：

| 原则 | HIQ 的落地方式 | 当前状态 |
|---|---|---|
| 用代码做规划 | UI、交互、协议改动先基于最合适的上游做 2–3 个可运行原型，录屏或截图给主人挑；不拿抽象方案书代替可运行代码 | 已写入 `AGENTS.md`；治理页本轮没有做多原型录屏 |
| 代码库就是 Agent 的记忆 | 把正确写法固化成组件、测试、lint、示例和 `AGENTS.md`，让“最容易的写法”就是正确写法；修复前先找现有模式 | `xtask lint` 已落地；新增能力仍需继续补示例和回归测试 |
| 注释只留锚点 | 删除叙述性、解释显而易见的注释；只保留来源、原因、事故和反直觉说明 | 新增行已拦截 TODO/临时方案/绕过去；历史注释未做全量清理 |
| 每个坏模式一条 lint | 每次事故都先加一条会红的规则，再修代码；只扫新增行，豁免必须带理由 | 已实现 4 类新增坏模式规则 |
| 全自动交付 | 每个改动由独立 verifier 会话随机/变异测试，证据绑定当前 revision，仅 L6+ 可自动合并，保留人工否决窗口和事后抽查 | 只有 Trust Ladder、ledger、`xtask mutate` 底座；**自动合并尚未实现** |

“全自动交付”在关闭第 6 节的证据门禁缺口前不启用。当前默认仍是：源码测试、
打包 E2E、安装版自测、人工确认后再合并。不得把这条写成已完成。
