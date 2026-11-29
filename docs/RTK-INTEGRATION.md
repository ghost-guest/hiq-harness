# RTK 集成

## 结论

HIQ 内置 `rtk-ai/rtk` 的 Apache-2.0 `rtk-oss` 版本，通过 Dima 的
**execution shell** 透明接入，不新增 MCP server，也不新增或修改工具定义。

接入点是：

```text
Dima exec
  -> Contents/Resources/bin/hiq-shell/bash   (Rust wrapper)
  -> rtk rewrite -- <script>                 (2s timeout, fail-open)
  -> /bin/bash -lc <rewritten-or-original>
```

## 为什么不走 MCP

MCP server 会把新工具写进 `tools` 数组。工具定义属于请求的稳定前缀 `P`，
新增或改动工具会让整个前缀缓存失效，和 HIQ 的缓存目标冲突。

RTK 是“执行前改写命令”的能力，不是模型需要看见的新工具。它应该藏在
`exec` 的进程边界里，模型仍然只看到原来的 `exec` 工具。

## 为什么不直接 `rtk run`

`rtk run` 会包住整条命令，改变 `-lc` 的语义、退出码、信号和后台任务行为。
这里只替换传给真实 bash 的 **script 文本**，保持 `exec` 的原有契约。

## 上游依据

- RTK Pi 扩展：`hooks/pi/rtk.ts:20` 固定 2 秒超时；`:40-52` 调用
  `rtk rewrite -- <cmd>`，只有 exit `0/3` 才采用 stdout；`:120-129` 跳过
  已带 `rtk ` 的命令和 `RTK_DISABLED=1`，任何异常都 fail-open。
- RTK 退出码实现：`src/hooks/rewrite_cmd.rs:111-123`。`0` 和 `3` 输出改写，
  `1`（无改写/不处理）和 `2`（RTK 自己的 deny）都不输出改写。
- RTK 规则入口：`src/discover/registry.rs:764-816`。heredoc、`$((` 等
  不可安全拆分的结构直接返回 `None`，不会强行改写。
- Dima 执行契约：`crates/dim-agent-capabilities/src/host_platform.rs:1892-1948`
  对 POSIX shell 固定构造 `shell -lc <command>`。
- Dima shell 检测：同文件 `:2668-2714` 只接受 basename 为
  `bash/zsh/sh/dash/ksh` 的可执行文件，并从 `SHELL`、`/etc/shells`、`PATH`
  收集候选。
- Dima shell 配置：`crates/dim-agent-capabilities/src/host_platform/exec_shell_settings.rs:99-123`
  写入 `{"version":1,"executablePath":"..."}`，并先用 `resolve_shell` 验证。
- RTK 配置边界：`src/core/config.rs:539-541` 从 `user_dirs::config()` 拼出
  普通 `config.toml`；`src/core/user_dirs.rs:48-64` 在 macOS 把它放在
  `~/Library/Application Support/rtk`。`src/core/pipeline_config.rs:79-89`
  的 `RTK_CONFIG_DIR` 只覆盖 pipeline 配置根目录。
- 内置过滤器：`src/lib.rs:1957` 在 `RTK_NO_TOML=1` 时直接跳过 TOML registry；
  该 registry 同时包含 `src/core/toml_filter.rs:35` 的内置过滤器，所以 HIQ
  不设置这个开关。

## HIQ 的适配

- `crates/hiq-rtk-shell` 是 Rust 包装器，安装为
  `Contents/Resources/bin/hiq-shell/bash`。名字必须是 `bash`，否则 Dima
  不会把它识别成受支持的 shell。
- `crates/orbit-dim-bridge` 启动 HIQ 自己的 Dima daemon 时：
  - 把 `hiq-shell` 目录追加到 `PATH`，让 Dima 的检测器看到 wrapper；
  - 把 `rtk` 所在目录放到 `PATH` 前面，保证改写后的 `rtk ...` 能找到内置版本；
  - 写入 `~/Library/Application Support/HIQ/dima/runtime/exec-shell.json`；
  - 设置 `HIQ_REAL_BASH`、`HIQ_RTK_BIN`、`HIQ_RTK_DATA_DIR`。
- 每次执行前，wrapper 只在参数是 `-c` / `-lc`（以及同类组合短选项）时
  改写 script；`-i`、`--version`、无 script 的调用全部原样透传。
- 改写结果只在 RTK exit `0/3` 且 stdout 非空时采用。RTK 缺失、超时、
  非零退出、stdout 为空、脚本含不可改写结构，都执行原命令。
- `HIQ_RTK_SHELL_ACTIVE=1` 防止 `$SHELL` 或嵌套 `bash` 再次进入 wrapper。
- HIQ 自己的 RTK 数据放在 `~/Library/Application Support/HIQ/rtk`：
  `RTK_DB_PATH`、`RTK_TEE_DIR`、`RTK_RECALL_DB` 都指向这里；
  `RTK_CONFIG_DIR` 只隔离 RTK 的 pipeline 配置（`pipeline.toml` /
  `pipelines/`），不是普通 `config.toml` 的路径覆盖。
- RTK 的普通 `config.toml` 仍按平台默认路径读取（macOS 为
  `~/Library/Application Support/rtk/config.toml`）。HIQ 不写它，但用户若
  在里面配置了 `[hooks] exclude_commands` 或 `[limits]`，会影响 HIQ 内
  RTK 的行为。这是上游当前没有 `RTK_CONFIG` 覆盖入口导致的边界；不要把它
  写成“完全不读全局配置”。
- 不设置 `RTK_NO_TOML=1`：RTK 的内置命令过滤器本身也由 TOML registry
  加载，设置它会连内置过滤器一起关掉，反而削弱工具输出压缩。HIQ 只通过
  `RTK_CONFIG_DIR` 把用户自定义 pipeline 文件与 HIQ 数据目录隔开。
- `RTK_TELEMETRY_DISABLED=1` 固定关闭遥测。

## 缓存影响

缓存命中率的物理式是 `P / (P + d)`：`P` 是稳定前缀，`d` 是当前新增。

RTK 不修改：

- system prompt
- `tools` 数组、工具顺序、工具描述
- 历史消息前缀

RTK 只可能缩小 `exec` 的工具结果，也就是 `d`。因此它不会降低前缀命中率；
在工具输出较大的场景，它会提高命中率。它不能单独把短会话从 94% 推到
99.5%，因为那取决于 `P` 的长度和 128-token 块对齐，见
`docs/CACHE-HIT-RATE-LAW.md`。

## 许可与边界

- 使用 `rtk-oss` release：Apache-2.0，包含 hook core 和命令过滤器，
  不包含 BUSL-1.1 的 compression engine。
- 二进制不提交 Git；`scripts/fetch-rtk.sh` 固定 `v1.2.1`、下载
  `rtk-oss-aarch64-apple-darwin.tar.gz` 并校验上游 `checksums.txt`。
- 这是“透明命令过滤”，不是权限系统。RTK 的 deny 退出码 `2` 在 HIQ 里
  仍按 fail-open 处理，审批边界继续由 Dima/HIQ 负责。

## 验证

```bash
cargo test -q -p hiq-rtk-shell
cargo test -q -p orbit-dim-bridge
HIQ_RTK_BIN="$PWD/vendor/bin/rtk" HIQ_REAL_BASH=/bin/bash \
  target/debug/hiq-rtk-shell -lc 'git status'
bash scripts/self-update.sh
```

安装版还应检查：

```bash
HIQ_RTK_DATA_DIR=/tmp/hiq-rtk-check \
  "$HOME/Applications/HIQ.app/Contents/Resources/bin/hiq-shell/bash" \
  -lc 'git status'
```

以及 Dima 的 `host.exec_shell.get` 返回的 `executablePath` 必须是
`.../Contents/Resources/bin/hiq-shell/bash`。
