#!/usr/bin/env python3
"""Compare per-request prefix-cache rates across agents on this machine.

Reads Magpie's usage log and buckets *real* model requests by prompt size.
The point is to compare like with like: a hit rate only means something next
to the prefix size it was measured at, because the provider matches cached
prefix in 64-token blocks and the rate is `P / (P + d)`.

    python3 scripts/cache-bench-by-agent.py
    python3 scripts/cache-bench-by-agent.py --agents codex,pi,hiq --min 1000
"""

import argparse
import json
import os
import statistics

BANDS = (
    ("<20K", 0, 20_000),
    ("20-50K", 20_000, 50_000),
    ("50-100K", 50_000, 100_000),
    ("100-200K", 100_000, 200_000),
    ("200K+", 200_000, float("inf")),
)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--usage",
        default=os.path.expanduser("~/.config/magpie/usage.jsonl"),
    )
    parser.add_argument("--agents", default="codex,pi,dima,hiq,deva")
    parser.add_argument("--min", type=int, default=1_000, help="ignore tiny prompts")
    args = parser.parse_args()

    wanted = {name.strip() for name in args.agents.split(",") if name.strip()}
    buckets: dict[str, dict[str, list[float]]] = {}
    with open(args.usage, encoding="utf-8") as handle:
        for line in handle:
            try:
                row = json.loads(line)
            except ValueError:
                continue
            agent = row.get("agent")
            if agent not in wanted:
                continue
            miss = row.get("in") or 0
            hit = row.get("cache_read") or 0
            total = miss + hit
            if total < args.min:
                continue
            for label, low, high in BANDS:
                if low <= total < high:
                    buckets.setdefault(agent, {}).setdefault(label, []).append(hit / total)
                    break

    header = f"{'agent':<8}" + "".join(f"{label:>22}" for label, _, _ in BANDS)
    print(header)
    print(f"{'':<8}" + "".join(f"{'median (n)':>22}" for _ in BANDS))
    for agent in sorted(buckets):
        cells = []
        for label, _, _ in BANDS:
            values = buckets[agent].get(label) or []
            cells.append(
                f"{100 * statistics.median(values):6.2f}% ({len(values)})"
                if values
                else "-"
            )
        print(f"{agent:<8}" + "".join(f"{cell:>22}" for cell in cells))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
