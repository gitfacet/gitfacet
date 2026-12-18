#!/usr/bin/env python3
"""Replay three parallel GitFacet checkouts on Linux, using private temporary caches."""

import json
import os
import shutil
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[1]
TURBO = ROOT / "node_modules/.bin/turbo"
BAZEL = ["bazel", "--nosystem_rc", "--nohome_rc"]
JOBS = 4
AGENTS = 3
TOOLS = ("turbo", "split", "bazel")


def bazel(dest):
    return BAZEL + [f"--output_base={dest.parent}/out-{dest.name}"]


def prepare(dest, tool):
    dest.mkdir()
    tracked = subprocess.check_output(["git", "ls-files", "-z", "server"], cwd=ROOT)
    for name in tracked.decode().split("\0")[:-1]:
        (dest / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, dest / name)
    if tool == "bazel":
        for name in (
            ".bazelversion",
            ".bazelrc",
            "BUILD.bazel",
            "MODULE.bazel",
            "MODULE.bazel.lock",
        ):
            shutil.copyfile(ROOT / name, dest / name)
        return
    # The control gives Cargo the same opportunity to reuse all deterministic ACL tests.
    package = json.loads((ROOT / "package.json").read_text())
    cargo = "cargo test --manifest-path server/Cargo.toml --locked --offline --lib --tests -p "
    package["scripts"] = {"acl": cargo + "acl", "core": cargo + "gitacl-core"}
    config = {
        "tasks": {
            "acl": {
                "inputs": [
                    "server/Cargo.toml",
                    "server/Cargo.lock",
                    "server/crates/acl/**",
                ]
            },
            "core": {"cache": False},
        },
        "globalPassThroughEnv": ["CARGO_*", "RUST*", "SCCACHE_*"],
    }
    if tool == "split":
        # Separate the expensive unit suite from tests that read the permissions fixtures.
        common = [
            "server/Cargo.toml",
            "server/Cargo.lock",
            "server/crates/acl/Cargo.toml",
            "server/crates/acl/src/**",
        ]
        package["scripts"]["acl"] = cargo.replace("--lib --tests", "--lib") + "acl"
        package["scripts"]["integration"] = (
            cargo.replace("--lib --tests", "--test compile --test push_compiles")
            + "acl"
        )
        config["tasks"]["acl"]["inputs"] = common
        config["tasks"]["integration"] = {
            "inputs": [*common, "server/crates/acl/tests/**"]
        }
    (dest / "package.json").write_text(json.dumps(package))
    shutil.copyfile(ROOT / "package-lock.json", dest / "package-lock.json")
    (dest / "turbo.json").write_text(json.dumps(config))
    (dest / ".gitignore").write_text("server/target/\n.turbo/\n")


def measure(base, tool, case, index):
    dest = base / f"{tool}-{index}"
    if case == "edit":
        # The core test binary includes the bytes of this file. Keep its JSON values intact.
        with (dest / "server/crates/core/src/person_id_vectors.json").open("a") as out:
            out.write("\n" * (index + 1))
    if case in ("fixture", "repeat"):
        with (dest / "server/crates/acl/tests/fixtures/demo/.permissions").open(
            "a"
        ) as out:
            out.write(f"\n# Agent {index}\n")
    if case == "source":
        # A behavior-preserving refactor in a library shared by every test binary.
        path = dest / "server/crates/acl/src/resolve.rs"
        old = "path.rfind('/').map_or(path, |i| &path[i + 1..])"
        new = "path.rsplit_once('/').map_or(path, |(_, name)| name)"
        source = path.read_text()
        if source.count(old) != 1:
            raise RuntimeError(
                "Review the base_name probe against the current ACL source."
            )
        path.write_text(source.replace(old, new))
    if tool == "bazel":
        cmd = bazel(dest) + [
            "test",
            "--config=pilot",
            "--lockfile_mode=error",
            f"--jobs={JOBS}",
            f"--remote_cache=unix:{base}/cache.sock",
            "--color=no",
            "//:rust_pilot",
        ]
        if case != "seed":
            cmd.append("--noremote_upload_local_results")
    else:
        cmd = [
            str(TURBO),
            "run",
            "acl",
            "core",
            *(["integration"] if tool == "split" else []),
            "--concurrency=1",
            "--output-logs=new-only",
            f"--cache-dir={base}/turbo",
            "--cache=local:rw" if case == "seed" else "--cache=local:r",
        ]
    start = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=dest,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    seconds = time.monotonic() - start
    text = proc.stdout
    if proc.returncode:
        raise RuntimeError(text)
    if tool == "bazel":
        cached = {"seed": 0, "fixture": 1, "repeat": 1, "source": 0}.get(case, 3)
        valid = (
            text.count("(cached)") == cached
            and f"Executed {4 - cached} out of 4 tests" in text
        )
    else:
        valid = "core: test result: ok. 40 passed;" in text
        if case in ("seed", "source") or (
            case in ("fixture", "repeat") and tool == "turbo"
        ):
            valid &= "acl: test result: ok. 86 passed;" in text
        else:
            valid &= "acl: cache hit" in text
        if case in ("seed", "fixture", "repeat", "source"):
            task = "integration" if tool == "split" else "acl"
            valid &= all(
                f"{task}: test result: ok. {n} passed;" in text for n in (1, 7)
            )
        elif tool == "split":
            valid &= "integration: cache hit" in text
    if not valid:
        raise RuntimeError(f"Unexpected test cache behavior in {dest.name}\n{text}")
    return seconds


def benchmark(base):
    for tool in TOOLS:
        for i in range(AGENTS + 1):
            prepare(base / f"{tool}-{i}", tool)
        measure(base, tool, "seed", 0)
    with ThreadPoolExecutor(AGENTS) as pool:
        for case in ("fresh", "warm", "edit", "fixture", "repeat", "source"):
            for tool in TOOLS:
                jobs = [
                    pool.submit(measure, base, tool, case, i)
                    for i in range(1, AGENTS + 1)
                ]
                times = [round(job.result(), 3) for job in jobs]
                print(
                    f"{case:6} {tool:5} {times}  median {median(times):.3f}s",
                    flush=True,
                )


def main():
    if not TURBO.exists():
        raise SystemExit("Install the pinned Turbo with npm ci --ignore-scripts first.")
    with tempfile.TemporaryDirectory(prefix="gf-bench-") as tmp:
        base = Path(tmp).resolve()
        # Do not inherit a remote compiler cache or a server socket from the host.
        for key in list(os.environ):
            if key.startswith("SCCACHE_") or key == "CARGO_TARGET_DIR":
                del os.environ[key]
        os.environ.update(
            CARGO_BUILD_JOBS=str(JOBS),
            RUSTC_WRAPPER="sccache",
            SCCACHE_CONF=str(base / "sccache.toml"),
            SCCACHE_DIR=str(base / "sccache"),
            SCCACHE_CACHE_SIZE="1G",
            SCCACHE_SERVER_UDS=str(base / "sccache.sock"),
            TURBO_TELEMETRY_DISABLED="1",
        )
        (base / "sccache.toml").write_text("[cache.disk]\n")
        with subprocess.Popen(
            [
                "bazel-remote",
                "--dir",
                str(base / "remote"),
                "--max_size",
                "2",
                "--grpc_address",
                f"unix://{base}/cache.sock",
                "--http_address",
                f"unix://{base}/status.sock",
                "--access_log_level",
                "none",
            ]
        ) as cache:
            try:
                for _ in range(100):
                    if (base / "cache.sock").is_socket():
                        break
                    if cache.poll() is not None:
                        raise SystemExit("Temporary cache failed to start.")
                    time.sleep(0.1)
                else:
                    raise SystemExit("Timed out starting the temporary cache.")
                benchmark(base)
            finally:
                cache.terminate()
                for dest in base.glob("bazel-*"):
                    if (base / f"out-{dest.name}").exists():
                        subprocess.run(
                            bazel(dest) + ["shutdown"], cwd=dest, check=False
                        )
                subprocess.run(
                    ["sccache", "--stop-server"], stdout=subprocess.DEVNULL, check=False
                )


if __name__ == "__main__":
    main()
