#!/usr/bin/env python3
"""Reads one metric from an instrumented relay (relay.py) and prints it.

Usage: metrics.py <relay base URL> <metric> [argument]

  ops               upstream Git operations: successful info/refs requests (each fetch,
                    ls-remote or push from FacetEngine starts with one)
  requests [kind]   HTTP requests (all kinds, or one kind)
  bytes [kind]      response bytes sent by the target (all kinds, or one kind)
  max-in-flight     most requests in flight at once
  faults            write faults applied
  max-gap <kind>    longest silence (s) seen by the client on requests of that kind
  durations <kind>  durations (s) of finished requests of that kind, one per line
"""
import json
import sys
import urllib.request


def get(base, what):
    with urllib.request.urlopen(f"{base}/__relay/{what}", timeout=10) as r:
        return json.load(r)


def main():
    base, metric = sys.argv[1], sys.argv[2]
    arg = sys.argv[3] if len(sys.argv) > 3 else ""
    if metric == "ops":
        log = get(base, "log")
        print(sum(1 for r in log if r["kind"].startswith("info-refs") and 200 <= r["status"] < 300))
    elif metric in ("requests", "bytes"):
        kinds = get(base, "stats")["kinds"]
        field = "requests" if metric == "requests" else "resp_bytes"
        print(sum(v[field] for k, v in kinds.items() if not arg or k == arg))
    elif metric == "max-in-flight":
        print(get(base, "stats")["max_in_flight"])
    elif metric == "faults":
        print(get(base, "stats")["faults_applied"])
    elif metric == "max-gap":
        log = [r for r in get(base, "log") if r["kind"] == arg]
        print("%.2f" % max((r["max_gap"] for r in log), default=0.0))
    elif metric == "durations":
        for r in get(base, "log"):
            if r["kind"] == arg and r["end"]:
                print("%.3f" % (r["end"] - r["start"]))
    else:
        sys.exit(f"unknown metric: {metric}")


if __name__ == "__main__":
    main()
