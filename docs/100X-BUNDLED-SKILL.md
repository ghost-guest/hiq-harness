# 100x Engineer 内置 Skill

## 结论

HIQ 内置 `DeadInternetStudios/100x-engineer-skill` v0.1.2 的完整 skill 套件，
来源固定为 commit `66fed571e8a69e9aab4b159c19101bc55355c925`，许可证 MIT。

这不是一个单文件 skill。上游 v0.1.2 由 13 个 skill 组成：

| Skill | 用途 |
|---|---|
| `100x` | 主流程：规划、实现、润色、验证、评审、交付报告 |
| `100x-mockup` | 约 15 分钟的快速可运行原型 |
| `100x-overnight` | 无人值守/过夜运行 |
| `100x-wrapup` | 截止时间模式 |
| `100x-report` | 已完成运行的排名与 gallery |
| `100x-setup` | 选择构建/评审模型 |
| `100x-continue` | 恢复未完成的 run |
| `100x-judge` | 第二轮模型评审 |
| `100x-grind` | 评审-修复循环直到通过 |
| `100x-solo` | 单模型自评审，不启动子 Agent |
| `100x-status` | 六行以内的状态回答 |
| `100x-adhd` | 小步问答，把松散想法收敛成 brief |
| `100x-bakeoff` | 有无 skill 的盲测 |

## 为什么选它

上游的核心机制与 HIQ 的治理方向一致，而且不是抽象口号：

1. **先把“完成”写成可检查的命题。** 每个 block 要求 state、transitions、
   preconditions、postconditions、invariants、liveness 六类属性，属性必须先在
   人为植入的 bug 上失败一次，之后才算有效。
2. **证据先于总结。** `finish` 从已保存的截图、测试输出、评审 finding 生成报告；
   缺证据时拒绝把 run 标成完成。
3. **独立评审。** 构建模型和评审模型分开，默认最多 5 轮；评审必须处理每条
   finding，接受、拒绝或延期都要写理由。
4. **反“almost works”。** 视觉、真实素材、移动端尺寸、关键流程都被列为验收项，
   不是只跑单元测试。
5. **可恢复。** `.100x/STATE.md`、`.100x/decisions.tsv`、`run.json` 和
   `verify/ledger.tsv` 让中断后的 run 能接着做，而不是靠上下文记忆。

这与 HIQ 的 `AGENTS.md` 中“用代码做规划、代码库就是记忆、每个坏模式一条 lint、
证据门禁”的方向一致，所以直接原样内置，不二次改写 skill 语义。

## 内置方式

源码固定在：

```text
apps/orbit/bundled-skills/
  100x/
  100x-adhd/
  ...
  100x-wrapup/
  LICENSE
  NOTICE.md
```

`orbit-pi` 通过 `include_dir!` 把这些文件编译进 App，不依赖安装目录里额外的
资源文件。启动时 `crate::bundled_skills::install()` 把它们落到：

```text
~/.agents/skills/<skill-name>/
```

这是 pi 的**最低优先级**发现根：

- 工作区 `.pi/skills` 或 `.agents/skills` 中的同名 skill 优先；
- 用户自己用 `100x install` 建的同名目录优先；
- HIQ 只更新带 `.hiq-bundled` 标记的目录，不覆盖未标记目录，也不跟随 symlink；
- 根标记 `.hiq-bundled-skills` 记录套件版本。删除某个内置 skill 后，它不会在
  下一次启动时立刻复活，只会在下一次套件版本更新时重新落盘。

每个落盘目录都带上游 `LICENSE` 和 `NOTICE.md`，满足 MIT 的版权与许可声明要求。

## 已知边界

上游把能力分成两部分：skill 文本 + `100x` CLI。CLI 负责时钟、截图、属性检查、
评审调用和报告生成。HIQ 本轮内置的是**skill 套件**，没有把 Node 22 的 CLI
一起塞进 App：

- HIQ 自身只使用 Rust + Go，不引入第三种运行时；
- skill 的 Stage 0 已写明，找不到 `100x` 时按上游固定版本安装；
- 因此“skills 出现在 HIQ 默认列表里”已成立，但“开箱即用完整 100x 流水线”
  仍取决于用户机器上的 `100x` CLI。

如果要把 CLI 也做成 HIQ 自带能力，正确做法不是把 Node 包进来，而是按上游
`lib/commands/*.mjs` 的行为用 Rust 重写，并保留同样的文件格式、命令语义和
失败条件；那是一个独立的大工程，不能在本轮用“差不多”的实现冒充。

## 维护

升级步骤：

1. 从上游取新 tag，记录 commit 和版本；
2. 只替换 `apps/orbit/bundled-skills/` 下的 skill 目录，不手改 skill 正文；
3. 更新 `bundled_skills.rs` 中的 `VERSION` / `COMMIT` / `BUNDLE_REVISION`；
4. 跑 `cargo test -p orbit-pi --bin orbit-pi bundled_skills`；
5. 跑 `bash scripts/self-update.sh` 安装并验证。

上游地址：<https://github.com/DeadInternetStudios/100x-engineer-skill>
