#!/usr/bin/env python3
"""Parse native facet maintenance and push-publication log evidence."""
from __future__ import annotations

import json
import re
import sys
from collections import Counter

ANSI = re.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07]*(?:\x07|\x1b\\))")
MAINTENANCE = re.compile(r"facet maintenance (completed|deferred|failed|skipped)\b")
PUBLICATION = re.compile(r"push publication\b")
FIELD = re.compile(r"([A-Za-z_][A-Za-z0-9_]*)=(\"[^\"]*\"|'[^']*'|[^\s]+)")
TIMESTAMP = re.compile(r"^\s*(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))\s")


def clean(text: str) -> str:
    return ANSI.sub("", text)


def fields(line: str) -> dict[str, object]:
    result: dict[str, object] = {}
    timestamp = TIMESTAMP.match(line)
    if timestamp:
        result["timestamp"] = timestamp.group(1)
    for key, raw in FIELD.findall(line):
        raw = raw.strip("\"'")
        if raw.lower() in {"true", "false"}:
            result[key] = raw.lower() == "true"
        else:
            try:
                result[key] = int(raw)
            except ValueError:
                try:
                    result[key] = float(raw)
                except ValueError:
                    result[key] = raw
    return result


def parse_maintenance(text: str) -> list[dict[str, object]]:
    records = []
    for line in clean(text).splitlines():
        match = MAINTENANCE.search(line)
        if match:
            record = fields(line)
            record["event"] = match.group(1)
            records.append(record)
        elif "repack deferred while readers hold pack descriptors" in line:
            records.append({"event": "deferred", "reason": "active_readers"})
        elif "maintenance fell back" in line:
            records.append({"event": "failed", "reason": "fallback"})
    return records


def aggregate_maintenance(text_or_records: str | list[dict[str, object]]) -> dict[str, object]:
    records = parse_maintenance(text_or_records) if isinstance(text_or_records, str) else text_or_records
    completed = [r for r in records if r.get("event") == "completed"]
    deferred = [r for r in records if r.get("event") == "deferred"]
    failed = [r for r in records if r.get("event") == "failed"]
    skipped = [r for r in records if r.get("event") == "skipped"]
    reasons = Counter(str(r.get("reason", "unknown")) for r in deferred)
    return {
        "runs": len(completed),
        "deferred": len(deferred),
        "deferrals_by_reason": dict(sorted(reasons.items())),
        "failures": len(failed),
        "skipped": len(skipped),
        "max_exclusive_ms": max((int(r.get("exclusive_ms", 0)) for r in completed), default=0),
        "max_duration_ms": max((int(r.get("duration_ms", 0)) for r in completed), default=0),
        "records": records,
    }


def parse_publications(text: str) -> list[dict[str, object]]:
    result = []
    for line in clean(text).splitlines():
        if PUBLICATION.search(line):
            record = fields(line)
            record["event"] = "push publication"
            result.append(record)
    return result


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: maintenance.py LOG", file=sys.stderr)
        return 2
    text = open(sys.argv[1], encoding="utf-8", errors="replace").read()
    print(json.dumps({"maintenance": aggregate_maintenance(text), "publications": parse_publications(text)}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
