# 用 hiq 开发 hiq（自举迭代）

目标：在 hiq 桌面里发现自身问题后，直接让同一个 agent 修仓库；agent 按项目
硬约束自己跑一条命令完成验证、打包、替换、重启。

## 一条命令

```bash
bash scripts/self-update.sh
```

它按顺序做六件事，任何一步失败都**不会替换**正在用的 app：

1. `cargo test -p harnessd`
2. `cargo test -p orbit-pi --bin orbit-pi`（全量 UI/协议测试）
3. `cargo build -p orbit-pi`
4. `PROFILE=release bundle-macos.sh`
5. 用打包产物跑 `scripts/smoke-app.sh`（真引擎 + hiq-proxy + harnessd + 真回合）
6. `ditto` 到 `~/Applications/hiq.app.new`，旧版移到 `.bak`，原子换名，后台重启

当前这条链路已经实际跑通：`harnessd` 全量、`orbit-pi` 全量、release 打包、
真回合、多会话切换、`/sop`、目标模式自动续跑到 `GOAL_COMPLETE`、L4 记忆召回、
`hiq/0.1.0` UA 全部通过后才替换。

调试时可跳过 release 编译：

```bash
PROFILE=debug bash scripts/self-update.sh
```

只安装不重启：

```bash
bash scripts/self-update.sh --no-relaunch
```

## 在会话里怎么用

1. 用 hiq 打开本仓库（`/Users/mac_522/Desktop/personal-Agentharness`）。
2. 描述问题，让 agent 直接改代码。根目录 `AGENTS.md` 的铁律仍然生效：
   先调研开源实现，不允许自发明 UI/协议。
3. 根目录 `AGENTS.md` 已把 self-update 写成硬约束：agent 修完必须自己在同一轮
   执行 `bash scripts/self-update.sh`，不需要用户再提醒。
4. 也可以手工执行 `bash scripts/self-update.sh`。
5. 脚本里的测试和 smoke 是硬门槛；失败会打印真实原因，旧版保持可用。

## 运行态约定

- **一会话一 harnessd**：每个会话有独立的线程、SSE 订阅、time-bus 和日志；
  切换会话不会停掉另一个会话的回合。
- **引擎由 `run-hiq.sh` 看护**：稳定 60 秒清零失败计数；崩溃后按
  1/2/4/8/15 秒退避重启，不永久放弃；进程还在但健康检查连续失败会主动重启。
- **SSE 续传**：重连带 `Last-Event-ID`，按 `seq` 去重；旧回合的重放事件
  不会结束当前回合。切换会话从 `latest_seq` 开始，不重绘历史。
- **出站 UA** 固定为 `hiq/<version>`，由进程边界的 `hiq-proxy` 改写。
  验身份只看 `/__hiq/health` 的 `user_agent`，不要用引擎日志猜。

## 边界

- `self-update` **不会**替你决定改动是否正确；它只保证构建、测试、真回合能过。
- 它运行在仓库目录，依赖本机已有的 `HARNESS_ENGINE_BIN` / `CODEWHALE_HOME`
  默认路径。换机器时用环境变量覆盖。
- 如果更新脚本是在被替换的那个会话里启动的，重启会结束当前回合；这是预期行为。
- 不要在未提交/未备份的实验分支上直接跑它；旧 `.app` 有备份，但源码没有。
- 修改的是当前会话正在用的二进制时，必须重启；没有热更新。源码改完但还没跑
  `self-update` 的会话仍在使用旧二进制，这是自举的预期边界。
- macOS 首次访问桌面/文档目录会弹 TCC 权限框，点一次「允许」即可；
  未授权时项目扫描/文件工具可能失败，但不会把失败伪装成成功。
