#!/usr/bin/env python3
"""Cold / steady / aggregate prompt-cache hit rates per session.

The harness-side source is `timebus.ndjson`: every real turn appends a
`kind="usage"` record with the provider's total prompt tokens and cached
tokens. Warm requests are maintenance traffic and are deliberately not part
of the turn ledger, so this is the ratio the model actually saw.

The Magpie JSONL is accepted as a second source because it is what the local
usage panel shows, but its `in` field is uncached input, not total input:

    hit = cache_read / (cache_read + in)

Usage:
    python3 scripts/cache-stats.py
    python3 scripts/cache-stats.py ~/proj/.harness/timebus.ndjson
    python3 scripts/cache-stats.py ~/.config/magpie/usage.jsonl --source magpie
    python3 scripts/cache-stats.py --check --target 0.99
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from collections import defaultdict
from datetime import datetime
from pathlib import Path


def read_jsonl(path: Path):
    with path.open(encoding="utf-8") as handle:
        for line_number, line in enumerate(handle, 1):
            line = line.strip()
            if not line:
                continue
            try:
                yield line_number, json.loads(line)
            except json.JSONDecodeError:
                print(f"skip {path}:{line_number}: invalid JSON", file=sys.stderr)


def timebus_records(path: Path):
    for line_number, entry in read_jsonl(path):
        if entry.get("kind") != "usage":
            continue
        payload = entry.get("payload") or {}
        input_tokens = int(payload.get("input_tokens") or 0)
        cached = int(payload.get("cached_tokens") or 0)
        if input_tokens <= 0:
            continue
        yield {
            "source": str(path),
            "order": (
                float(entry.get("at_ms") or 0) / 1000.0,
                int(entry.get("seq") or line_number),
            ),
            "session": payload.get("thread") or payload.get("session") or "unknown",
            "model": payload.get("model") or "",
            "effort": payload.get("effort") or "",
            "total": input_tokens,
            "hit": min(cached, input_tokens),
        }


def iso_order(value, fallback: float) -> float:
    """Sortable epoch for ISO-8601 timestamps; fall back to the line order."""
    try:
        return datetime.fromisoformat(str(value)).timestamp()
    except (TypeError, ValueError):
        return fallback


def magpie_records(path: Path):
    for line_number, entry in read_jsonl(path):
        cached = int(entry.get("cache_read") or 0)
        miss = int(entry.get("in") or 0)
        total = cached + miss
        if total <= 0:
            continue
        yield {
            "source": str(path),
            "order": (iso_order(entry.get("t"), line_number), line_number),
            "session": entry.get("session") or "unknown",
            "agent": str(entry.get("agent") or ""),
            "model": entry.get("served") or entry.get("model") or "",
            "effort": entry.get("effort") or "",
            "total": total,
            "hit": cached,
            # A first-turn warm is a one-token, cache-cold maintenance call.
            # It is the unavoidable cold write, not a real user turn; mixing
            # it into the average makes a 10-turn session look like 74%.
            "warm": int(entry.get("out") or 0) <= 1 and cached == 0,
        }


def default_paths() -> list[Path]:
    paths: list[Path] = []
    home_log = Path.home() / ".config" / "magpie" / "usage.jsonl"
    if home_log.is_file():
        paths.append(home_log)
    cwd_log = Path.cwd() / ".harness" / "timebus.ndjson"
    if cwd_log.is_file():
        paths.append(cwd_log)
    return paths


def pct(hit: int, total: int) -> float:
    return 100.0 * hit / total if total else 0.0


def summarize(rows: list[dict]) -> dict:
    rows.sort(key=lambda row: row["order"])
    per_session: dict[str, list[dict]] = defaultdict(list)
    for row in rows:
        per_session[row["session"]].append(row)

    sessions = []
    cold_hit = cold_total = steady_hit = steady_total = 0
    for session, session_rows in sorted(
        per_session.items(), key=lambda item: item[1][0]["order"]
    ):
        first = session_rows[0]
        rest = session_rows[1:]
        cold_hit += first["hit"]
        cold_total += first["total"]
        steady_hit += sum(row["hit"] for row in rest)
        steady_total += sum(row["total"] for row in rest)
        first_hit_turn = next(
            (index for index, row in enumerate(session_rows, 1) if row["hit"] > 0),
            None,
        )
        sessions.append(
            {
                "session": session,
                "model": first["model"],
                "requests": len(session_rows),
                "cold_hit_rate": pct(first["hit"], first["total"]),
                "steady_hit_rate": pct(
                    sum(row["hit"] for row in rest),
                    sum(row["total"] for row in rest),
                ),
                "aggregate_hit_rate": pct(
                    sum(row["hit"] for row in session_rows),
                    sum(row["total"] for row in session_rows),
                ),
                "ttfh": first_hit_turn,
            }
        )

    total_hit = sum(row["hit"] for row in rows)
    total_tokens = sum(row["total"] for row in rows)
    return {
        "requests": len(rows),
        "sessions": len(per_session),
        "cold_hit_rate": pct(cold_hit, cold_total),
        "steady_hit_rate": pct(steady_hit, steady_total),
        "aggregate_hit_rate": pct(total_hit, total_tokens),
        "detail": sessions,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", help="JSONL files (default: Magpie + cwd timebus)")
    parser.add_argument(
        "--source",
        choices=("auto", "timebus", "magpie"),
        default="auto",
        help="record shape; auto infers from the first usable line",
    )
    parser.add_argument("--json-out", default="")
    parser.add_argument("--check", action="store_true", help="exit 1 below the target")
    parser.add_argument("--target", type=float, default=0.99)
    parser.add_argument(
        "--exclude-warm",
        action="store_true",
        help="drop one-token cold maintenance calls (Magpie only)",
    )
    parser.add_argument("--since", default="", help="only rows at/after this ISO-8601 time")
    parser.add_argument("--session", default="", help="only sessions containing this text")
    parser.add_argument(
        "--agent",
        choices=("hiq", "mozilla", "any"),
        default="hiq",
        help="Magpie agent filter; use 'any' for direct-engine measurements",
    )
    args = parser.parse_args()

    paths = [Path(raw).expanduser() for raw in args.paths] or default_paths()
    paths = [path for path in paths if path.is_file()]
    if not paths:
        print("no JSONL input found", file=sys.stderr)
        return 2

    rows: list[dict] = []
    for path in paths:
        source = args.source
        if source == "auto":
            source = "magpie" if "magpie" in str(path) else "timebus"
        rows.extend(magpie_records(path) if source == "magpie" else timebus_records(path))
    excluded = 0
    if args.since:
        cutoff = iso_order(args.since, 0.0)
        rows = [row for row in rows if row["order"][0] >= cutoff]
    if args.session:
        rows = [row for row in rows if args.session in row["session"]]
    if args.agent != "any":
        wanted = "mozilla" if args.agent == "mozilla" else "hiq"
        rows = [
            row
            for row in rows
            if row.get("agent", "").lower() == wanted or row.get("agent", "") == ""
        ]
    if args.exclude_warm:
        kept = [row for row in rows if not row.get("warm")]
        excluded = len(rows) - len(kept)
        rows = kept
    if not rows:
        print("no usage records found", file=sys.stderr)
        return 2

    summary = summarize(rows)
    summary["paths"] = [str(path) for path in paths]
    if args.json_out:
        Path(args.json_out).write_text(
            json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8"
        )

    print(
        f"requests={summary['requests']} sessions={summary['sessions']} "
        f"cold={summary['cold_hit_rate']:.1f}% "
        f"steady={summary['steady_hit_rate']:.1f}% "
        f"aggregate={summary['aggregate_hit_rate']:.1f}%"
        + (f" (warm excluded: {excluded})" if args.exclude_warm else "")
    )
    for row in summary["detail"]:
        ttfh = "-" if row["ttfh"] is None else str(row["ttfh"])
        print(
            f"  {row['session'][:24]:24} {row['model'][:28]:28} "
            f"n={row['requests']:3} cold={row['cold_hit_rate']:6.1f}% "
            f"steady={row['steady_hit_rate']:6.1f}% "
            f"all={row['aggregate_hit_rate']:6.1f}% ttfh={ttfh}"
        )

    if args.check and summary["aggregate_hit_rate"] < args.target * 100.0:
        print(
            f"FAIL: aggregate {summary['aggregate_hit_rate']:.1f}% "
            f"< target {args.target * 100.0:.1f}%",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
