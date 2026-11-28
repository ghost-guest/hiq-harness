#!/usr/bin/env bash
# 把一条命令放进**新会话**里跑。
#
# 为什么需要：`nohup … &` 只让命令忽略 SIGHUP。整棵进程树仍然属于调用者的
# 会话/进程组；终端或上层工具收尾时按进程组清理，脚本和它的子进程一起消失。
# 实测：`self-update.sh` 后台重启后，`run-hiq.sh` 被回收，顺手带走了引擎，
# 而界面和 proxy 还活着 —— 界面显示「已连接」，一发消息就是
# `POST /v1/threads → 无法连接引擎`。
#
# macOS 没有 util-linux 的 `setsid`，用 Python 的 os.setsid() 达到同样效果：
# fork 出来的新会话没有控制终端，SIGHUP 不会沿着终端传下来。
#
# 用法：detach_run <log-file> <command...>
detach_run() {
  local log="$1"
  shift
  mkdir -p "$(dirname "$log")"
  python3 - "$log" "$@" <<'PY'
import os
import sys

log = sys.argv[1]
argv = sys.argv[2:]

pid = os.fork()
if pid:
    # 父进程立刻返回，让调用方继续（或退出）而不等待。
    print(pid)
    os._exit(0)

os.setsid()
fd = os.open(log, os.O_CREAT | os.O_WRONLY | os.O_APPEND, 0o644)
null = os.open(os.devnull, os.O_RDONLY)
os.dup2(null, 0)
os.dup2(fd, 1)
os.dup2(fd, 2)
os.execvp(argv[0], argv)
PY
}
