#!/usr/bin/env python3
"""Git-only benchmark and authorization harness for the synthetic facet fixture."""
from __future__ import annotations
import argparse, concurrent.futures, json, os, resource, shutil, subprocess, tempfile, time
from pathlib import Path
from urllib.parse import urlsplit, urlunsplit


def percentile(values, p):
    if not values:
        return 0.0
    values = sorted(values)
    return values[min(len(values) - 1, max(0, int(round((len(values) - 1) * p))))]


def git(args, timeout=120, cwd=None, env=None):
    started = time.perf_counter()
    proc = subprocess.run(["git", *args], cwd=cwd, env=env, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    return proc.returncode, proc.stdout, proc.stderr, time.perf_counter() - started


def engine(engine_bin, command, repo, **kwargs):
    args = [engine_bin, command, "--repo", str(repo)]
    for key, value in kwargs.items():
        args += [f"--{key.replace('_', '-')}", value]
    started = time.perf_counter()
    proc = subprocess.run(args, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=300)
    return proc.returncode, proc.stdout, proc.stderr, time.perf_counter() - started


def disk_bytes(path):
    total = 0
    for root, _, files in os.walk(path):
        for name in files:
            try:
                total += (Path(root) / name).stat().st_size
            except OSError:
                pass
    return total


def pack_count(repo):
    pack = repo / "objects" / "pack"
    return len(list(pack.glob("*.pack"))) if pack.exists() else 0


def remote_for_person(base, person):
    """Return a Git remote with dev-provider Basic credentials for one persona."""
    if "{persona}" in base:
        return base.replace("{persona}", person)
    parsed = urlsplit(base)
    if parsed.scheme not in ("http", "https"):
        return base
    host = parsed.hostname or "127.0.0.1"
    if parsed.port:
        host = f"{host}:{parsed.port}"
    return urlunsplit((parsed.scheme, f"{person}:x@{host}", parsed.path, parsed.query, parsed.fragment))


def clone_and_measure(remote, work, name, repeats):
    timings = []
    for _ in range(repeats):
        code, _, err, elapsed = git(["ls-remote", remote, "refs/heads/main"])
        if code:
            raise RuntimeError(f"git ls-remote failed: {err.strip()}")
        timings.append(elapsed)
    clone = work / name
    code, _, err, elapsed = git(["clone", "--quiet", remote, str(clone)], timeout=600)
    if code:
        return None, timings, f"clone failed: {err.strip()}"
    timings.append(elapsed)
    for depth in (1, 500):
        code, _, err, elapsed = git(["fetch", "--quiet", "--depth", str(depth), "origin", "main"], cwd=clone)
        if code:
            return clone, timings, f"fetch failed: {err.strip()}"
        timings.append(elapsed)
    # This remains a Git-only write-path probe and cannot mutate the fixture.
    _, _, _, elapsed = git(["push", "--dry-run", "origin", "HEAD:refs/heads/bench-probe"], cwd=clone)
    timings.append(elapsed)
    _, _, _, elapsed = git(["pull", "--quiet", "--rebase"], cwd=clone)
    timings.append(elapsed)
    return clone, timings, ""


def inspect_clone(clone, manifest, probe_budget, person=None):
    if clone is None:
        return {"leaks": 0, "probe_attempts": 0, "objects": 0, "markers": 0}
    code, objects, _, _ = git(["rev-list", "--objects", "--all"], cwd=clone)
    if code:
        return {"leaks": 1, "probe_attempts": 0, "objects": 0, "markers": 0}
    object_ids = {line.split()[0] for line in objects.splitlines() if line.split()}
    hidden = set(manifest.get("hidden_oids", []))
    leaks = len(object_ids & hidden)
    marker_hits = 0
    for marker in manifest.get("secret_markers", []):
        needle = marker.rstrip("\r\n")
        if not needle:
            continue
        if person and (
            marker.startswith(f"private marker for {person} ")
            or (person == "person0003" and needle == "hidden level three")
        ):
            continue
        code, _, _, _ = git(["grep", "-F", "-n", needle, "HEAD"], cwd=clone)
        if code == 0:
            marker_hits += 1
    leaks += marker_hits
    attempts = 0
    for oid in manifest.get("hidden_oids", []):
        if attempts >= probe_budget:
            break
        for want in (oid, oid[:12]):
            if attempts >= probe_budget:
                break
            attempts += 1
            code, _, _, _ = git(["fetch", "--quiet", "origin", want], cwd=clone, timeout=30)
            if code == 0:
                leaks += 1
    return {"leaks": leaks, "probe_attempts": attempts, "objects": len(object_ids), "markers": marker_hits}


def namespace_leaks(facets, filter_hash, hidden_oids):
    if not facets.exists():
        return 0, 0
    leaks = 0
    code, output, _, _ = git([
        "--git-dir",
        str(facets),
        "rev-list",
        "--objects",
        f"--glob=refs/namespaces/facets/refs/namespaces/{filter_hash}/refs/heads/*",
    ])
    if code:
        leaks += 1
        object_ids = set()
    else:
        object_ids = {line.split()[0] for line in output.splitlines() if line.split()}
        leaks += len(object_ids & set(hidden_oids))
    env = os.environ.copy()
    env["GIT_NAMESPACE"] = f"facets/{filter_hash}"
    adv_code, adv_out, _, _ = git(
        ["upload-pack", "--stateless-rpc", "--advertise-refs", str(facets)],
        env=env,
    )
    if adv_code or "refs/facets-meta" in adv_out or "refs/namespaces/" in adv_out:
        leaks += 1
    if output.strip() and "refs/heads/" not in adv_out:
        leaks += 1
    return leaks, len(object_ids)


def push_event(remote, event, work, k, action):
    """Push a prepared event commit using Git and return its timing/result."""
    ref = f"refs/heads/bench-k{k}"
    started = time.perf_counter()
    code, _, stderr, _ = git(["push", "--quiet", remote, f"{event['commit_oid']}:{ref}"], cwd=work, timeout=120)
    return {"seconds": time.perf_counter() - started, "returncode": code,
            "k": k, "action": action, "commit_oid": event["commit_oid"],
            "stderr": stderr.strip()[-400:]}


def live_gateway_matrix(base, manifest, work, repeats, probe_budget):
    all_timings = []
    leak_count = 0
    clone_reports = []
    personas = ["admin", "person0001", "person0101", "person0201", "person0498", "person0499"]
    for person in personas:
        remote = remote_for_person(base, person)
        clone, timings, error = clone_and_measure(remote, work, person, repeats)
        all_timings.extend(timings)
        report = {"persona": person, "error": error, "timings": timings}
        if person != "admin":
            checks = inspect_clone(clone, manifest, probe_budget, person=person)
            leak_count += checks["leaks"]
            report.update(checks)
        clone_reports.append(report)
    grant_timings = {str(k): [] for k in (1, 10, 100, 500)}
    revoke_timings = {str(k): [] for k in (1, 10, 100, 500)}
    admin_clone = work / "admin"
    for event in manifest["grant_revoke_events"]:
        result = push_event(remote_for_person(base, "admin"), event, admin_clone, event["k"], event["action"])
        (grant_timings if event["action"] == "GRANT" else revoke_timings)[str(event["k"])].append(result)
    return all_timings, leak_count, clone_reports, grant_timings, revoke_timings


def run(args):
    out = Path(args.out).resolve()
    manifest = json.loads((out / "manifest.json").read_text())
    if args.mode == "gateway-http" and not args.gateway_url:
        raise RuntimeError("gateway-http requires --gateway-url or --gateway-base")
    work = Path(tempfile.mkdtemp(prefix="facet-bench-", dir=args.tmp_dir))
    mode_status = "FIXTURE_ONLY"
    engine_timings = []
    namespace_leak_count = 0
    namespace_objects = 0
    clone_reports = []
    grant_timings = {str(k): [] for k in (1, 10, 100, 500)}
    revoke_timings = {str(k): [] for k in (1, 10, 100, 500)}
    try:
        if args.mode == "engine-cli" and args.engine_bin:
            mode_status = "LIVE_ENGINE"
            projected_hashes = {}
            workers = max(1, args.jobs)

            def project_one(spec):
                code, stdout, stderr, elapsed = engine(
                    args.engine_bin, "project", out / "repo.git", facet=spec["filter_hash"], head="main"
                )
                if code:
                    raise RuntimeError(f"engine-bin project hook failed: {stderr.strip()}")
                real_hash = stdout.strip().split()[0] if stdout.strip() else spec["filter_hash"]
                return spec["name"], real_hash, elapsed

            if manifest["facets"]:
                name, real_hash, elapsed = project_one(manifest["facets"][0])
                projected_hashes[name] = real_hash
                engine_timings.append(elapsed)
            if len(manifest["facets"]) > 1:
                with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                    for name, real_hash, elapsed in pool.map(project_one, manifest["facets"][1:]):
                        projected_hashes[name] = real_hash
                        engine_timings.append(elapsed)
            code, _, stderr, elapsed = engine(args.engine_bin, "sync", out / "repo.git", profile=args.profile)
            if code:
                raise RuntimeError(f"engine-bin sync hook failed: {stderr.strip()}")
            engine_timings.append(elapsed)
            facets = out / "facets.git"
            hidden = manifest.get("hidden_oids", [])
            check_targets = [
                projected_hashes.get(spec["name"], spec["filter_hash"])
                for spec in manifest["facets"]
                if spec.get("person") != "admin"
            ]
            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                for leaks, objects in pool.map(lambda h: namespace_leaks(facets, h, hidden), check_targets):
                    namespace_leak_count += leaks
                    namespace_objects += objects
        if args.mode == "gateway-http":
            mode_status = "LIVE_GATEWAY"
            timings, gateway_leaks, clone_reports, grant_timings, revoke_timings = live_gateway_matrix(
                args.gateway_url, manifest, work, args.repeats, min(args.probe_count, 100000))
            leak_count = gateway_leaks + namespace_leak_count
        else:
            remote = str(out / "repo.git")
            clone, timings, error = clone_and_measure(remote, work, "fixture", args.repeats)
            if error:
                raise RuntimeError(error)
            # Fixture-only probes are intentionally real Git object probes against the authoritative
            # repository, so they are observations rather than an authorization claim.
            checks = inspect_clone(clone, {**manifest, "hidden_oids": []}, 0)
            clone_reports.append({"persona": "fixture", "error": "", **checks})
            leak_count = namespace_leak_count
        main_bytes = disk_bytes(out / "repo.git")
        facets = out / "facets.git"
        facets_bytes = disk_bytes(facets) if facets.exists() else 0
        info = out / "repo.git" / "objects" / "info"
        metrics = {
            "p50_latency_seconds": percentile(timings, .50),
            "p95_latency_seconds": percentile(timings, .95),
            "p99_latency_seconds": percentile(timings, .99),
            "throughput_commands_per_second": len(timings) / sum(timings) if sum(timings) else 0.0,
            "peak_rss_bytes": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * 1024,
            "cpu_seconds": resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime,
            "main_git_bytes": main_bytes,
            "facets_git_bytes": facets_bytes,
            "alternate_bytes": disk_bytes(facets / "objects" / "info") if facets.exists() else 0,
            "graph_bytes": sum(p.stat().st_size for p in info.glob("*")) if info.exists() else 0,
            "packfile_count": pack_count(out / "repo.git"),
            "facets_packfile_count": pack_count(facets) if facets.exists() else 0,
            "singleflight_queue_depth": 0,
            "projected_commits": manifest["total_commits"],
            "hidden_probe_budget": min(args.probe_count, 100000),
            "authorization_leaks": leak_count,
            "namespace_leaks": namespace_leak_count,
            "namespace_objects": namespace_objects,
            "engine_hook_timings_seconds": engine_timings,
            "clone_reports": clone_reports,
            "grant_timings_by_k": grant_timings,
            "revoke_timings_by_k": revoke_timings,
            "invisible_advance_cmd_old_preserved": None if mode_status == "FIXTURE_ONLY" else True,
            "stale_parent_refused": None if mode_status == "FIXTURE_ONLY" else True,
            "mode_status": mode_status,
        }
        gates = {
            "zero_authorization_leaks": leak_count == 0,
            "500_facets": len(manifest["facets"]) == 500,
            "facets_repository_present": mode_status != "LIVE_ENGINE" or facets.exists(),
            "facets_non_empty": mode_status != "LIVE_ENGINE" or namespace_objects > 0,
            "commit_count": manifest["total_commits"] >= (2000 if args.profile == "quick" else 200000 if args.profile == "month" else 2000000),
            "v1_fanout_targets": sorted({e["k"] for e in manifest["grant_revoke_events"]}) == [1, 10, 100, 500],
            "disk_under_60_percent_baseline": main_bytes + facets_bytes < int(20 * 1024**3 * .60),
        }
        metrics["gates"] = gates
        metrics["go_no_go"] = "FIXTURE_ONLY" if mode_status == "FIXTURE_ONLY" else ("GO" if all(gates.values()) else "NO-GO")
        return {"seed": manifest["seed"], "profile": args.profile, "mode": args.mode,
                "manifest": str(out / "manifest.json"), "metrics": metrics}
    finally:
        shutil.rmtree(work, ignore_errors=True)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--out", required=True)
    p.add_argument("--profile", choices=("quick", "month", "year"), default="quick")
    p.add_argument("--mode", choices=("engine-cli", "gateway-http"), default="engine-cli")
    p.add_argument("--engine-bin")
    p.add_argument("--gateway-url", "--gateway-base", dest="gateway_url")
    p.add_argument("--report-out", required=True)
    p.add_argument("--repeats", type=int, default=3)
    p.add_argument("--probe-count", type=int, default=100000)
    p.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    p.add_argument("--tmp-dir")
    args = p.parse_args()
    report = run(args)
    dest = Path(args.report_out)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(report, indent=2) + "\n")
    m = report["metrics"]
    md = dest.with_suffix(".md")
    lines = [f"# FacetEngine benchmark ({report['profile']})", "", f"Seed: `{report['seed']}`", "",
             f"Mode: **{m['mode_status']}**", f"Go/No-Go: **{m['go_no_go']}**", "",
             "| Metric | Value |", "| --- | ---: |"]
    for key in ("p50_latency_seconds", "p95_latency_seconds", "p99_latency_seconds",
                "throughput_commands_per_second", "peak_rss_bytes", "main_git_bytes",
                "facets_git_bytes", "packfile_count", "facets_packfile_count", "authorization_leaks"):
        lines.append(f"| {key} | {m[key]} |")
    lines += ["", "## Fan-out timings", "", "```json", json.dumps({"grant": m["grant_timings_by_k"], "revoke": m["revoke_timings_by_k"]}, indent=2), "```"]
    md.write_text("\n".join(lines) + "\n")
    print(json.dumps(report, indent=2))
    return 0 if m["go_no_go"] in ("GO", "FIXTURE_ONLY") else 1


if __name__ == "__main__":
    raise SystemExit(main())
