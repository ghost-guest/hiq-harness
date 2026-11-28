#!/usr/bin/env python3
"""按请求归因缓存 miss：前缀是否被改写，还是只追加了新消息。

移植自 Reasonix `internal/runtime/agent/cache_shape.go`：

- `BodyChain`：逐条消息累计哈希，两条请求在较短长度处比较；
- `compareBody`：返回 `carried`（共同消息数）与 `changed`（旧前缀是否被改写）；
- `CaptureShape`/`CompareShape`：system 与 tools 的哈希单独比较。

与 Reasonix 不同的是输入：这里读的是真实上游抓包（每个请求一个 body JSON），
所以能把 provider 报的 `miss` 与本地新增字节对齐。

用法：
    python3 scripts/cache-attribution.py /tmp/hiq-cache-real.XXXX/requests
    python3 scripts/cache-attribution.py DIR --usage ~/.config/magpie/usage.jsonl --tail 20
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import os
import sys
from typing import Any


def sha(value: Any) -> str:
    payload = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(payload.encode()).hexdigest()


def message_bytes(message: dict[str, Any]) -> int:
    return len(json.dumps(message, ensure_ascii=False))


def message_hashes(messages: list[dict[str, Any]]) -> list[str]:
    chain: list[str] = []
    acc = ""
    for message in messages:
        acc = sha({"prev": acc, "message": message})
        chain.append(acc)
    return chain


def compare_body(
    previous: list[str], current: list[str]
) -> tuple[int, bool]:
    carried = min(len(previous), len(current))
    if carried == 0:
        return 0, False
    return carried, previous[carried - 1] != current[carried - 1]


def role_of(message: dict[str, Any]) -> str:
    role = message.get("role") or "?"
    if role == "tool":
        return "tool"
    if role == "assistant" and message.get("tool_calls"):
        return "assistant(tool_calls)"
    return str(role)


def load_bodies(directory: str) -> list[tuple[str, dict[str, Any]]]:
    bodies = []
    for path in sorted(glob.glob(os.path.join(directory, "req-*.json"))):
        with open(path, "rb") as handle:
            bodies.append((os.path.basename(path), json.load(handle)))
    return bodies


def load_usage(path: str, start: int) -> list[dict[str, Any]]:
    if not path or not os.path.exists(path):
        return []
    rows = []
    with open(path) as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except json.JSONDecodeError:
                continue
    return rows[start:]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("requests", help="包含 req-*.json 的抓包目录")
    parser.add_argument("--usage", default=os.environ.get("MAGPIE_USAGE", ""))
    parser.add_argument("--usage-start", type=int, default=0)
    parser.add_argument("--tail", type=int, default=0, help="只打印最后 N 个请求")
    args = parser.parse_args()

    bodies = load_bodies(args.requests)
    if not bodies:
        print(f"没有找到 req-*.json：{args.requests}", file=sys.stderr)
        return 1
    usage = load_usage(args.usage, args.usage_start)

    previous_messages: list[dict[str, Any]] = []
    previous_chain: list[str] = []
    previous_system = ""
    previous_tools = ""
    rows = []
    prefixes = []

    for index, (name, body) in enumerate(bodies):
        messages = body.get("messages") or []
        system = sha(messages[0]) if messages and messages[0].get("role") == "system" else ""
        tools = sha(body.get("tools") or [])
        chain = message_hashes(messages)
        carried, rewritten = compare_body(previous_chain, chain)
        new_messages = messages[carried:]
        new_chars = sum(message_bytes(message) for message in new_messages)
        # The provider's prompt starts at the system message and includes the
        # tools block, so both belong to the cached prefix. Reasonix's BodyChain
        # covers messages only because `CompareShape` hashes system/tools apart;
        # the arithmetic here has to count them to match provider usage.
        static_chars = message_bytes(messages[0]) if messages else 0
        static_chars += len(
            json.dumps(body.get("tools") or [], ensure_ascii=False)
        )
        prefix_chars = static_chars + sum(
            message_bytes(message) for message in messages[:carried]
        )

        system_changed = bool(previous_system) and previous_system != system
        tools_changed = bool(previous_tools) and previous_tools != tools
        rows.append(
            {
                "name": name,
                "index": index + 1,
                "carried": carried,
                "rewritten": rewritten,
                "system_changed": system_changed,
                "tools_changed": tools_changed,
                "new_chars": new_chars,
                "new_tokens": round(new_chars / 4),
                "prefix_chars": prefix_chars,
                "by_role": {},
            }
        )
        for message in new_messages:
            role = role_of(message)
            rows[-1]["by_role"][role] = rows[-1]["by_role"].get(role, 0) + message_bytes(message)
        prefixes.append((prefix_chars / 4, rows[-1]["new_tokens"]))

        previous_messages = messages
        previous_chain = chain
        previous_system = system
        previous_tools = tools

    selected = rows[-args.tail :] if args.tail else rows
    print(
        f"{'req':>4} {'prefix':>7} {'new':>5} {'carried':>7} {'rewrite':>7} "
        f"{'sys':>4} {'tools':>5}  new_by_role"
    )
    total_prefix = total_new = 0
    for row in selected:
        prefix_tokens = round(row["prefix_chars"] / 4)
        total_prefix += prefix_tokens
        total_new += row["new_tokens"]
        new_by_role = " ".join(
            f"{role}={round(chars / 4)}t" for role, chars in sorted(row["by_role"].items())
        )
        print(
            f"{row['index']:>4} {prefix_tokens:>7} {row['new_tokens']:>5} "
            f"{row['carried']:>7} {'YES' if row['rewritten'] else '-':>7} "
            f"{'YES' if row['system_changed'] else '-':>4} "
            f"{'YES' if row['tools_changed'] else '-':>5}  {new_by_role}"
        )

    if total_prefix + total_new:
        print(
            f"\n局部算术命中率（按字节估算）: "
            f"{100.0 * total_prefix / (total_prefix + total_new):.2f}%"
        )

    rewrites = [row for row in rows if row["rewritten"]]
    system_changes = [row for row in rows if row["system_changed"]]
    tool_changes = [row for row in rows if row["tools_changed"]]
    if rewrites or system_changes or tool_changes:
        print(
            f"失败：前缀改写 {len(rewrites)} 次，system 改写 {len(system_changes)} 次，"
            f"tools 改写 {len(tool_changes)} 次"
        )
        return 2

    if usage:
        print("\n上游用量（in=miss, cache_read=hit）")
        aligned = 0
        for row, entry in zip(rows[-args.tail :] if args.tail else rows, usage):
            miss = entry.get("in", 0)
            hit = entry.get("cache_read", 0)
            rate = 100.0 * hit / max(miss + hit, 1)
            print(
                f"  {row['name']:<12} local~{row['new_tokens']:>5}t "
                f"upstream miss={miss:>6} hit={hit:>6} rate={rate:6.2f}%"
            )
            aligned += 1
        if aligned < len(rows):
            print(f"  （usage 只够对齐 {aligned} 条）")

    print("\nPASS 前缀只追加、system/tools 全程不变")
    return 0


if __name__ == "__main__":
    sys.exit(main())
