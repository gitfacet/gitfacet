#!/usr/bin/env python3
"""Compare the tests that actually passed under Cargo and Bazel, including duplicates."""

import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def passed(command):
    print("+", *command, flush=True)
    result = subprocess.run(
        command,
        cwd=ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    if result.returncode:
        sys.stderr.write(result.stdout)
        raise SystemExit(result.returncode)
    names = Counter(re.findall(r"^test (.+?) \.\.\. ok$", result.stdout, re.MULTILINE))
    if not names or re.search(r"^test .+ \.\.\. ignored", result.stdout, re.MULTILINE):
        sys.stderr.write(result.stdout)
        raise SystemExit("Expected Rust test names and no ignored tests.")
    return names


def main():
    cargo = passed(
        [
            "cargo",
            "test",
            "--manifest-path",
            "server/Cargo.toml",
            "--locked",
            "-p",
            "acl",
            "-p",
            "gitacl-core",
            "--lib",
            "--tests",
            "--color=never",
        ]
    )
    bazel = passed(
        [
            os.environ.get("BAZEL", "bazel"),
            "test",
            "--config=pilot",
            "--nocache_test_results",
            "--test_output=all",
            "--color=no",
            "//:rust_pilot",
        ]
    )
    if cargo != bazel:
        raise SystemExit(f"Cargo only: {cargo - bazel}\nBazel only: {bazel - cargo}")
    print(f"Matched {sum(cargo.values())} passing Rust tests.")


if __name__ == "__main__":
    main()
