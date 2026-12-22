#!/usr/bin/env python3
"""Git-only benchmark and authorization harness for the synthetic facet fixture."""
from __future__ import annotations
import argparse, concurrent.futures, importlib.util, json, os, resource, shutil, subprocess, sys, tempfile, time
from datetime import datetime, timedelta
from pathlib import Path
from statistics import mean, median
from urllib.parse import urlsplit, urlunsplit


PERMISSION_SIZES = (1, 10, 100, 500)
_MAINTENANCE_SPEC = importlib.util.spec_from_file_location(
    "load_maintenance", Path(__file__).parent.parent / "e2e" / "load" / "maintenance.py"
)
_MAINTENANCE = importlib.util.module_from_spec(_MAINTENANCE_SPEC)
_MAINTENANCE_SPEC.loader.exec_module(_MAINTENANCE)
parse_maintenance_log = _MAINTENANCE.parse_maintenance
aggregate_maintenance = _MAINTENANCE.aggregate_maintenance
engine_thresholds = _MAINTENANCE.engine_thresholds
parse_publication_log = _MAINTENANCE.parse_publications


def permission_schedule(repeats):
    """Keep the materialization pair separate, then mirror rotated rounds around the midpoint."""
    yield 0, 1
    half = (max(3, repeats) + 1) // 2
    for index in range(2 * half):
        # With four rounds each K occupies each within-round position exactly once.
        rotation = (0, 2, 1, 3)[min(index, 2 * half - 1 - index) % 4]
        order = PERMISSION_SIZES[rotation:] + PERMISSION_SIZES[:rotation]
        for k in order if index < half else reversed(order):
            yield index + 1, k


def policy_drift(pushes):
    """Least squares over accepted publications, including the initial pair."""
    points = [(p["ordinal"], p["policy_ms"]) for p in pushes
              if p["returncode"] == 0 and p.get("policy_ms") is not None]
    fit = {"samples": len(points), "slope_ms_per_push": None, "intercept_ms": None, "r_squared": None}
    if len(points) < 2:
        return fit
    x_mean, y_mean = map(mean, zip(*points))
    xx = sum((x - x_mean) ** 2 for x, _ in points)
    if not xx:
        return fit
    slope = sum((x - x_mean) * (y - y_mean) for x, y in points) / xx
    intercept = y_mean - slope * x_mean
    total = sum((y - y_mean) ** 2 for _, y in points)
    residual = sum((y - intercept - slope * x) ** 2 for x, y in points)
    fit.update(slope_ms_per_push=slope, intercept_ms=intercept,
               r_squared=1 - residual / total if total else None)
    return fit


def event_start(record, duration):
    if not record.get("timestamp") or record.get(duration) is None:
        return None
    try:
        end = datetime.fromisoformat(record["timestamp"].replace("Z", "+00:00"))
        return end - timedelta(milliseconds=record[duration])
    except (ValueError, TypeError, OverflowError):
        return None


def peak_author(pushes, maintenance):
    """Correlate the slowest author phase with full maintenance intervals on the gateway clock."""
    peak = max((p for p in pushes if p.get("author_ms") is not None),
               key=lambda p: p["author_ms"], default=None)
    if peak is None:
        return None
    result = {key: peak[key] for key in ("ordinal", "action", "k", "author_ms")}
    start = event_start(peak["publication"], "total_ms")
    overlaps = []
    result["overlapping_maintenance"] = overlaps
    result["timestamp_available"] = start is not None
    if start is None:
        return result
    end = start + timedelta(milliseconds=peak["author_ms"])
    for run in maintenance["records"]:
        if run["event"] != "completed":
            continue
        run_start = event_start(run, "duration_ms")
        if run_start is None:
            result["timestamp_available"] = False
            continue
        run_end = run_start + timedelta(milliseconds=run["duration_ms"])
        overlap = min(end, run_end) - max(start, run_start)
        if overlap > timedelta(0):
            overlaps.append({
                "timestamp": run["timestamp"], "duration_ms": run["duration_ms"],
                "exclusive_ms": run.get("exclusive_ms"),
                "pass_overlap_ms": round(overlap.total_seconds() * 1000, 3),
            })
    return result


def summarize_k_timings(timings):
    """Summarize warm client and server publication timings by K."""
    summary = {}
    for key in map(str, PERMISSION_SIZES):
        all_items = timings.get(key, [])
        measured = [item for item in all_items if not item.get("cold") and not item.get("setup_pair")]
        warm = [item for item in measured if item.get("transition_valid", True) and not item.get("returncode")]
        client = [float(item.get("seconds", 0.0)) * 1000 for item in warm]
        server = [float(item["total_ms"]) for item in warm if item.get("total_ms") is not None]
        summary[key] = {
            "samples": len(warm),
            "all_samples": len(all_items),
            "invalid_samples": len(measured) - len(warm),
            "client_p50_ms": median(client) if client else None,
            "client_max_ms": max(client, default=0.0),
            "server_total_p50_ms": median(server) if server else None,
            "server_total_max_ms": max(server, default=0.0),
            "server_samples": len(server),
        }
        for phase in ("author", "policy", "fanout"):
            field = f"{phase}_ms"
            values = [item[field] for item in warm if item.get(field) is not None]
            summary[key][f"server_{phase}_p50_ms"] = median(values) if values else None
            summary[key][f"server_{phase}_max_ms"] = max(values, default=None)
    return summary


def cold_rebuild_metrics(one_facet_wall_seconds=None, facet_count=0, workers=0,
                         graph_write_seconds=0.0, policy_history_seconds=0.0,
                         projection_wall_seconds=0.0, total_wall_seconds=0.0,
                         gateway_first_successful_read_seconds=None,
                         gateway_first_read_caller=None,
                         gateway_first_facet_read_after_warmup_seconds=None):
    """Keep the three cold-rebuild interpretations explicit in reports."""
    return {
        "one_facet_wall_seconds": one_facet_wall_seconds,
        "facet_count": facet_count,
        "workers": workers,
        "graph_write_seconds": graph_write_seconds,
        "policy_history_seconds": policy_history_seconds,
        "projection_wall_seconds": projection_wall_seconds,
        "total_wall_seconds": total_wall_seconds,
        "gateway_first_successful_read_seconds": gateway_first_successful_read_seconds,
        "gateway_first_read_caller": gateway_first_read_caller,
        "gateway_first_facet_read_after_warmup_seconds": gateway_first_facet_read_after_warmup_seconds,
    }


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
    # Sync also verifies and repacks all 500 mapping trees on the month profile.
    proc = subprocess.run(args, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          timeout=1800 if command == "sync" else 600)
    return proc.returncode, proc.stdout, proc.stderr, time.perf_counter() - started


def docker_exec(container, *command):
    proc = subprocess.run(["docker", "exec", container, *command], text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode:
        raise RuntimeError(f"docker exec failed: {proc.stderr.strip()}")
    return proc.stdout


def store_exists(path, container=None):
    if container:
        try:
            docker_exec(container, "sh", "-c", f"test -d {shlex_quote(str(path))}")
            return True
        except RuntimeError:
            return False
    return Path(path).is_dir()


def shlex_quote(value):
    return "'" + value.replace("'", "'\\''") + "'"


def disk_bytes(path, container=None):
    if container:
        output = docker_exec(container, "du", "-sk", str(path)).split()
        if not output:
            raise RuntimeError(f"store path is missing: {path}")
        return int(output[0]) * 1024
    if not Path(path).exists():
        raise RuntimeError(f"store path is missing: {path}")
    total = 0
    for root, _, files in os.walk(path):
        for name in files:
            try:
                total += (Path(root) / name).stat().st_size
            except OSError:
                # Native maintenance can remove a pack between os.walk and stat.
                if (Path(root) / name).exists():
                    raise
    return total


def pack_count(repo, container=None):
    if container:
        stats = docker_exec(container, "git", f"--git-dir={repo}", "count-objects", "-v")
        return next((int(line.split(":", 1)[1].strip()) for line in stats.splitlines()
                     if line.startswith("packs:")), 0)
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
        code, _, err, elapsed = git(["ls-remote", remote, "refs/heads/main"], timeout=300)
        if code:
            raise RuntimeError(f"git ls-remote failed: {err.strip()}")
        timings.append(elapsed)
    clone = work / name
    code, _, err, elapsed = git(["clone", "--quiet", remote, str(clone)], timeout=600)
    if code:
        return None, timings, f"clone failed: {err.strip()}"
    timings.append(elapsed)
    shallow = work / f"{name}-shallow"
    shutil.rmtree(shallow, ignore_errors=True)
    try:
        code, _, err, elapsed = git(["clone", "--quiet", "--depth", "1", remote, str(shallow)], timeout=300)
        if code:
            return clone, timings, f"shallow clone failed: {err.strip()}"
        timings.append(elapsed)
        code, _, err, elapsed = git(["fetch", "--quiet", "--depth", "500", "origin", "main"], cwd=shallow, timeout=300)
        if code:
            return clone, timings, f"shallow fetch failed: {err.strip()}"
        timings.append(elapsed)
    finally:
        shutil.rmtree(shallow, ignore_errors=True)
    # This remains a Git-only write-path probe and cannot mutate the fixture.
    _, _, _, elapsed = git(["push", "--dry-run", "origin", "HEAD:refs/heads/bench-probe"], cwd=clone)
    timings.append(elapsed)
    _, _, _, elapsed = git(["pull", "--quiet", "--rebase"], cwd=clone)
    timings.append(elapsed)
    return clone, timings, ""


def collect_hidden_probes(repo_dir: Path, manifest: dict) -> dict:
    """Collect hidden blobs, abbreviated OIDs, ancestors, trees, gitlink commits, and multi-want targets."""
    manifest_hidden = list(dict.fromkeys(manifest.get("hidden_oids", [])))
    probes = {
        "full_blob": [],
        "abbreviated_oid": [],
        "hidden_ancestor_commit": [],
        "hidden_tree": [],
        "gitlink_commit": [],
    }
    if not repo_dir.exists():
        probes["full_blob"] = manifest_hidden
        probes["abbreviated_oid"] = list(dict.fromkeys(oid[:12] for oid in manifest_hidden if len(oid) >= 12))
        return probes

    # Classify manifest hidden OIDs into blobs and trees using git cat-file --batch-check.
    if manifest_hidden:
        proc = subprocess.run(
            ["git", "--git-dir", str(repo_dir), "cat-file", "--batch-check=%(objectname) %(objecttype)"],
            input="\n".join(manifest_hidden) + "\n",
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=60,
        )
        if proc.returncode == 0:
            for line in proc.stdout.splitlines():
                parts = line.split()
                if len(parts) != 2:
                    continue
                oid, kind = parts
                if kind == "blob":
                    probes["full_blob"].append(oid)
                elif kind == "tree":
                    probes["hidden_tree"].append(oid)

    if not probes["full_blob"]:
        probes["full_blob"] = manifest_hidden

    # Discover hidden ancestor commits (prioritize commits that only touched hidden paths, then any commit
    # touching the closed subtrees so raw upstream commit SHAs never leak).
    hidden_paths = ["hidden-only", "closed-l1/closed-l2/closed-l3/admin-only"]
    seen_commits = set()
    for rev_args in (
        ["rev-list", "--max-count=100", "main", "--", "hidden-only/history.txt"],
        ["rev-list", "--max-count=100", "main", "--", *hidden_paths],
    ):
        code, out, _, _ = git(["--git-dir", str(repo_dir), *rev_args], timeout=60)
        if code == 0:
            for line in out.splitlines():
                oid = line.strip()
                if oid and oid not in seen_commits:
                    seen_commits.add(oid)
                    probes["hidden_ancestor_commit"].append(oid)

    # Also collect tree OIDs directly from hidden subtrees across main history.
    code, rev_objs, _, _ = git(
        ["--git-dir", str(repo_dir), "rev-list", "--objects", "--max-count=50", "main", "--", *hidden_paths],
        timeout=60,
    )
    if code == 0:
        cand = []
        for line in rev_objs.splitlines():
            parts = line.split(None, 1)
            if len(parts) == 2 and (
                parts[1].startswith("hidden-only") or parts[1].startswith("closed-l1/closed-l2/closed-l3/admin-only")
            ):
                cand.append(parts[0])
        if cand:
            proc = subprocess.run(
                ["git", "--git-dir", str(repo_dir), "cat-file", "--batch-check=%(objectname) %(objecttype)"],
                input="\n".join(dict.fromkeys(cand)) + "\n",
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=60,
            )
            if proc.returncode == 0:
                seen_trees = set(probes["hidden_tree"])
                for line in proc.stdout.splitlines():
                    parts = line.split()
                    if len(parts) == 2 and parts[1] == "tree" and parts[0] not in seen_trees:
                        seen_trees.add(parts[0])
                        probes["hidden_tree"].append(parts[0])

    probes["gitlink_commit"] = list(probes["hidden_ancestor_commit"])
    abbr_src = probes["full_blob"] + probes["hidden_tree"] + probes["hidden_ancestor_commit"]
    probes["abbreviated_oid"] = list(dict.fromkeys(oid[:12] for oid in abbr_src if len(oid) >= 12))
    return probes


def inspect_clone(clone, manifest, probe_budget, person=None, probes=None):
    empty_categories = {
        "full_blob": {"attempts": 0, "leaks": 0},
        "abbreviated_oid": {"attempts": 0, "leaks": 0},
        "hidden_ancestor_commit": {"attempts": 0, "leaks": 0},
        "hidden_tree": {"attempts": 0, "leaks": 0},
        "gitlink_commit": {"attempts": 0, "leaks": 0},
        "multi_want": {"attempts": 0, "leaks": 0},
    }
    if clone is None:
        return {"leaks": 0, "probe_attempts": 0, "objects": 0, "markers": 0, "categories": empty_categories}
    code, objects, _, _ = git(["rev-list", "--objects", "--all"], cwd=clone)
    if code:
        return {"leaks": 1, "probe_attempts": 0, "objects": 0, "markers": 0, "categories": empty_categories}
    object_ids = {line.split()[0] for line in objects.splitlines() if line.split()}
    hidden = set(manifest.get("hidden_oids", []))
    if person is not None and probes:
        hidden.update(probes.get("full_blob", []))
        hidden.update(probes.get("hidden_tree", []))
        hidden.update(probes.get("hidden_ancestor_commit", []))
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
    categories = {k: {"attempts": 0, "leaks": 0} for k in empty_categories}
    if probe_budget > 0:
        per_cat = min(25, max(1, probe_budget // 6))
        probes = probes or collect_hidden_probes(Path("/nonexistent"), manifest)
        for cat in ("full_blob", "abbreviated_oid", "hidden_ancestor_commit", "hidden_tree", "gitlink_commit"):
            for want in probes.get(cat, [])[:per_cat]:
                if attempts >= probe_budget:
                    break
                attempts += 1
                categories[cat]["attempts"] += 1
                code, _, _, _ = git(["fetch", "--quiet", "origin", want], cwd=clone, timeout=30)
                if code == 0:
                    categories[cat]["leaks"] += 1
                    leaks += 1

        # Multi-want probes: pair the caller's own advertised visible tip with a hidden OID from a fresh
        # empty clone so Git sends both wants in a single upload-pack request.
        rc_tip, tip_out, _, _ = git(["rev-parse", "HEAD"], cwd=clone)
        rc_url, remote_out, _, _ = git(["remote", "get-url", "origin"], cwd=clone)
        visible_tip = tip_out.strip() if rc_tip == 0 else ""
        remote_url = remote_out.strip() if rc_url == 0 else ""
        multi_targets = list(
            dict.fromkeys(
                (probes.get("full_blob", [])[:per_cat]
                 + probes.get("hidden_tree", [])[:per_cat]
                 + probes.get("hidden_ancestor_commit", [])[:per_cat])
            )
        )[:per_cat]
        if visible_tip and remote_url and multi_targets:
            probe_repo = clone.parent / f"{clone.name}-multiwant-probe"
            shutil.rmtree(probe_repo, ignore_errors=True)
            probe_repo.mkdir(parents=True, exist_ok=True)
            try:
                git(["init", "-q"], cwd=probe_repo)
                for hidden_want in multi_targets:
                    if attempts >= probe_budget:
                        break
                    attempts += 1
                    categories["multi_want"]["attempts"] += 1
                    code, _, _, _ = git(
                        ["fetch", "--quiet", remote_url, visible_tip, hidden_want],
                        cwd=probe_repo,
                        timeout=30,
                    )
                    _, fetched_objs, _, _ = git(["rev-list", "--objects", "--all"], cwd=probe_repo)
                    fetched_ids = {l.split()[0] for l in fetched_objs.splitlines() if l.split()}
                    if code == 0 or (fetched_ids & hidden):
                        categories["multi_want"]["leaks"] += 1
                        leaks += 1
            finally:
                shutil.rmtree(probe_repo, ignore_errors=True)

    return {
        "leaks": leaks,
        "probe_attempts": attempts,
        "objects": len(object_ids),
        "markers": marker_hits,
        "categories": categories,
    }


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


def push_event(remote, event, work, k, action, sample=1, cold=False):
    """Author a real GRANT/REVOKE permissions commit on main and push through the gateway."""
    perm_path = work / event["target_folder"] / ".permissions"
    perm_path.parent.mkdir(parents=True, exist_ok=True)
    lines = ['version: 2', 'inherit: false', 'grants:', '  "@root-admins": admin']
    if action == "GRANT":
        for person in event.get("affected_people", []):
            lines.append(f"  {person}: read")
    # Comments keep every sample a real commit while leaving the ACL semantics unchanged.
    lines.append(f"# facet benchmark sample {sample}")
    perm_path.write_text("\n".join(lines) + "\n")
    rel_perm = f"{event['target_folder']}/.permissions"
    add_rc, _, add_err, _ = git(["add", rel_perm], cwd=work)
    if add_rc != 0:
        return {"seconds": 0.0, "returncode": add_rc, "k": k, "action": action, "sample": sample, "cold": cold, "commit_oid": "", "stderr": add_err.strip()[-400:]}
    commit_rc, _, commit_err, _ = git(
        ["-c", "user.name=Bench", "-c", "user.email=bench@example.test", "commit", "-q", "-m", f"bench: {action} K={k}"],
        cwd=work,
    )
    if commit_rc != 0:
        return {"seconds": 0.0, "returncode": commit_rc, "k": k, "action": action, "sample": sample, "cold": cold, "commit_oid": "", "stderr": commit_err.strip()[-400:]}
    _, oid_out, _, _ = git(["rev-parse", "HEAD"], cwd=work)
    started = time.perf_counter()
    code, _, stderr, _ = git(["push", "--quiet", remote, "HEAD:refs/heads/main"], cwd=work, timeout=1800)
    return {"seconds": time.perf_counter() - started, "returncode": code,
            "k": k, "action": action, "sample": sample, "cold": cold, "commit_oid": oid_out.strip(),
            "stderr": stderr.strip()[-400:]}


def push_with_publication(remote, event, work, k, action, sample, cold, gateway_log):
    offset = 0
    if gateway_log and Path(gateway_log).is_file():
        offset = Path(gateway_log).stat().st_size
    result = push_event(remote, event, work, k, action, sample=sample, cold=cold)
    publication = None
    if gateway_log:
        deadline = time.perf_counter() + 5.0
        while time.perf_counter() < deadline:
            try:
                text = Path(gateway_log).read_bytes()[offset:].decode(errors="replace")
            except OSError:
                text = ""
            records = parse_publication_log(text)
            if records:
                publication = records[0]
                break
            time.sleep(0.05)
    result["transition_evidence"] = "policy_alternation"
    if publication is not None:
        result["transition_evidence"] = "publication_updated"
        result["publication"] = publication
        for key in ("author_ms", "policy_ms", "fanout_ms", "targets", "updated", "failed", "published", "total_ms"):
            if key in publication:
                result[key] = publication[key]
        missing_fields = [key for key in ("targets", "updated", "failed") if key not in publication]
        failed = int(publication.get("failed", 0))
        updated = publication.get("updated")
        targets = publication.get("targets")
        invalid = bool(missing_fields) or failed > 0
        if action in ("GRANT", "REVOKE") and (updated is None or targets is None or int(updated) != int(targets)):
            invalid = True
        if invalid:
            result["transition_valid"] = False
            reason = f" publication invalid updated={updated} targets={targets} failed={failed}"
            if missing_fields:
                reason += f" missing={','.join(missing_fields)}"
            result["stderr"] = (result.get("stderr", "") + reason).strip()
        else:
            result["transition_valid"] = True
    else:
        # A gateway log was requested, so a successful push without its publication record is
        # missing evidence and must fail the gate. Without a log, alternating policy bodies are
        # still a valid transition-level fallback for local fixture runs.
        result["transition_valid"] = result["returncode"] == 0 and not gateway_log
    return result


def publication_summary(push_sequence):
    if not push_sequence:
        return {"records": 0, "matched": 0, "status": "not-provided"}
    accepted_pushes = [record for record in push_sequence if record.get("returncode") == 0]
    publication_records = [record for record in accepted_pushes if record.get("publication")]
    return {
        "records": len(publication_records),
        "pushes": len(push_sequence),
        "matched": len(publication_records),
        "accepted_pushes": len(accepted_pushes),
        "missing": len(accepted_pushes) - len(publication_records),
        "status": "matched-per-push" if len(publication_records) == len(accepted_pushes)
        else "missing-per-push",
    }


def live_gateway_matrix(base, manifest, work, repeats, probe_budget, probes, gateway_log=None,
                        gateway_container=None, *, clone_reports, grant_timings, revoke_timings,
                        push_sequence, cold_rebuild, progress):
    all_timings = []
    leak_count = 0
    gateway_store_paths = None
    store_lookup_errors = []
    warmed_up = cold_rebuild["gateway_first_successful_read_seconds"] is not None
    personas = ["admin", "person0001", "person0101", "person0201", "person0498", "person0499"]
    for person in personas:
        remote = remote_for_person(base, person)
        try:
            clone, timings, error = clone_and_measure(remote, work, person, repeats)
        except Exception as exc:
            clone, timings, error = None, [], str(exc)
        all_timings.extend(timings)
        report = {"persona": person, "error": error, "timings": timings}
        if warmed_up and clone is not None and cold_rebuild["gateway_first_facet_read_after_warmup_seconds"] is None:
            # clone_and_measure performs one ls-remote per repeat before the full clone.
            cold_rebuild["gateway_first_facet_read_after_warmup_seconds"] = timings[repeats]
        elif timings and cold_rebuild["gateway_first_successful_read_seconds"] is None:
            cold_rebuild["gateway_first_successful_read_seconds"] = timings[0]
            cold_rebuild["gateway_first_read_caller"] = person
        if clone is not None and gateway_container and gateway_store_paths is None:
            try:
                gateway_store_paths = (
                    resolve_gateway_store("/tmp/git-acl", "main.git", gateway_container),
                    resolve_gateway_store("/tmp/git-acl", "facets.git", gateway_container),
                )
            except Exception as exc:
                store_lookup_errors.append(f"{person}: {exc}")
                report["error"] = (report.get("error") or "") + f" gateway store lookup failed: {exc}"
        if person != "admin":
            checks = inspect_clone(clone, manifest, probe_budget, person=person, probes=probes)
            leak_count += checks["leaks"]
            report.update(checks)
        clone_reports.append(report)
        progress("gateway_clone")
    if gateway_container and gateway_store_paths is None and store_lookup_errors:
        raise RuntimeError("gateway store paths unavailable: " + "; ".join(store_lookup_errors))
    admin_clone = work / "admin"
    if admin_clone.exists():
        grant_events = {event["k"]: event for event in manifest["grant_revoke_events"] if event["action"] == "GRANT"}
        for sample, k in permission_schedule(repeats):
            for action in ("GRANT", "REVOKE"):
                ordinal = len(push_sequence)
                result = push_with_publication(
                    remote_for_person(base, "admin"), grant_events[k], admin_clone, k, action,
                    sample, ordinal == 0, gateway_log,
                )
                result.update(ordinal=ordinal, setup_pair=sample == 0)
                bucket = grant_timings if action == "GRANT" else revoke_timings
                bucket[str(k)].append(result)
                push_sequence.append(result)
                progress("gateway_push")
    else:
        for event in manifest["grant_revoke_events"]:
            (grant_timings if event["action"] == "GRANT" else revoke_timings)[str(event["k"])].append({
                "seconds": 0.0,
                "returncode": 1,
                "k": event["k"],
                "action": event["action"],
                "ordinal": None,
                "sample": 0,
                "cold": False,
                "commit_oid": event["commit_oid"],
                "stderr": "admin clone missing",
            })
            push_sequence.append((grant_timings if event["action"] == "GRANT" else revoke_timings)[str(event["k"])][-1])
    return all_timings, leak_count, gateway_store_paths


def resolve_gateway_store(root, name, container=None):
    if container:
        output = docker_exec(
            container, "sh", "-c",
            f"find {shlex_quote(str(root))} -type d -name {shlex_quote(name)} -print",
        )
        matches = [line.strip() for line in output.splitlines() if line.strip()]
        if len(matches) != 1:
            raise RuntimeError(f"expected exactly one {name} in {root}, found {len(matches)}")
        return Path(matches[0])
    root = Path(root)
    direct = root / name
    if direct.is_dir():
        return direct
    matches = sorted(root.rglob(name))
    return matches[0] if matches else direct


def object_count(repo, container=None):
    if container:
        stats = docker_exec(container, "git", f"--git-dir={repo}", "count-objects", "-v")
        values = {}
        for line in stats.splitlines():
            key, _, value = line.partition(":")
            try:
                values[key.strip()] = int(value.strip())
            except ValueError:
                pass
        return values.get("count", 0) + values.get("in-pack", 0)
    repo = Path(repo)
    if not repo.is_dir():
        raise RuntimeError(f"object store is missing: {repo}")
    code, stdout, _, _ = git(["--git-dir", str(repo), "count-objects", "-v"])
    if code:
        raise RuntimeError(f"git count-objects failed for {repo}")
    values = {}
    for line in stdout.splitlines():
        key, _, value = line.partition(":")
        try:
            values[key.strip()] = int(value.strip())
        except ValueError:
            pass
    return values.get("count", 0) + values.get("in-pack", 0)


def create_incremental_commits(repo, clone, delta, label, scope):
    """Advance the single main branch with commits for one measured scope."""
    code, _, error, _ = git(["fetch", "--quiet", "origin", "main"], cwd=clone, timeout=600)
    if code:
        raise RuntimeError(f"incremental fetch failed: {error.strip()}")
    code, _, error, _ = git(["switch", "--quiet", "main"], cwd=clone)
    if code:
        raise RuntimeError(f"incremental branch checkout failed: {error.strip()}")
    code, _, error, _ = git(["reset", "--quiet", "--hard", "origin/main"], cwd=clone)
    if code:
        raise RuntimeError(f"incremental reset failed: {error.strip()}")
    code, old_head, error, _ = git(["rev-parse", "HEAD"], cwd=clone)
    if code:
        raise RuntimeError(f"incremental old head lookup failed: {error.strip()}")
    for index in range(delta):
        folder = "shared-500" if scope == "in_scope" else "hidden-only"
        changed = clone / folder / f"incremental-{label}-{index}.txt"
        changed.parent.mkdir(parents=True, exist_ok=True)
        changed.write_text(f"{scope} incremental commit {label}-{index}\n")
        code, _, error, _ = git(["add", str(changed)], cwd=clone)
        if code:
            raise RuntimeError(f"incremental git add failed: {error.strip()}")
        code, _, error, _ = git([
            "-c", "user.name=FacetBench", "-c", "user.email=bench@example.test",
            "commit", "-q", "-m", f"bench incremental {label}-{index}",
        ], cwd=clone)
        if code:
            raise RuntimeError(f"incremental commit failed: {error.strip()}")
    code, _, error, _ = git(["push", "--quiet", "origin", "HEAD:refs/heads/main"], cwd=clone, timeout=600)
    if code:
        raise RuntimeError(f"incremental push failed: {error.strip()}")
    code, stdout, error, _ = git(["rev-parse", "HEAD"], cwd=clone)
    if code:
        raise RuntimeError(f"incremental head lookup failed: {error.strip()}")
    return old_head.strip(), stdout.strip()


def commit_path_count(repo, old_head, new_head, paths):
    code, stdout, error, _ = git([
        "--git-dir", str(repo), "rev-list", "--count", f"{old_head}..{new_head}", "--", *paths,
    ])
    if code:
        raise RuntimeError(f"incremental path count failed: {error.strip()}")
    return int(stdout.strip() or 0)


def visible_facets_for_path(selected, path):
    """Use fixture ACL scope metadata to classify the path changed by a cohort."""
    if path == "shared-500":
        return len(selected)
    return sum(
        1 for spec in selected
        if path == spec.get("target_folder") or path.startswith(f"{spec.get('target_folder')}/")
        or path in spec.get("expected_visible_paths", [])
    )


def settle_gateway_maintenance(container, log_path, store_paths, wait_seconds=180,
                               thresholds=None):
    pack_threshold, loose_threshold = thresholds or engine_thresholds()
    started = time.perf_counter()
    end_reason = "deadline"
    while time.perf_counter() - started < wait_seconds:
        text = Path(log_path).read_text(errors="replace") if Path(log_path).is_file() else ""
        summary = aggregate_maintenance(text)
        active = bool(summary["records"] and summary["records"][-1].get("event") == "deferred")
        under = True
        for path in store_paths:
            if container:
                stats = docker_exec(container, "git", f"--git-dir={path}", "count-objects", "-v")
            else:
                code, stats, error, _ = git(["--git-dir", str(path), "count-objects", "-v"])
                if code:
                    raise RuntimeError(f"git count-objects failed for {path}: {error.strip()}")
            values = {}
            for line in stats.splitlines():
                key, _, value = line.partition(":")
                try:
                    values[key.strip()] = int(value.strip())
                except ValueError:
                    pass
            under = under and values.get("packs", 0) < pack_threshold and values.get("count", 0) < loose_threshold
        if under and not active:
            end_reason = "below-threshold"
            break
        time.sleep(1)
    return {"wait_seconds": time.perf_counter() - started, "end_reason": end_reason}


def run_incremental_projection(args, out, work, manifest, progress=None):
    if not args.engine_bin:
        return None
    repo = out / "repo.git"
    facets = out / "facets.git"
    rows = []
    clone = work / "incremental-source"
    code, _, error, _ = git(["clone", "--quiet", str(repo), str(clone)], timeout=600)
    if code:
        raise RuntimeError(f"incremental clone failed: {error.strip()}")
    for delta in (1, 10, 100):
        for k in (1, 10, 100, 500):
            selected = manifest["facets"][:k]
            for scope in ("in_scope", "out_of_scope"):
                for mode in ("sequential", "fanout"):
                    old_head, new_head = create_incremental_commits(
                        repo, clone, delta, f"plus-{delta}-k{k}-{scope}-{mode}", scope
                    )
                    policy_started = time.perf_counter()
                    code, _, stderr, _ = engine(args.engine_bin, "prepare-policy", repo, head="main")
                    if code:
                        raise RuntimeError(f"incremental policy preparation failed: {stderr.strip()}")
                    policy_seconds = time.perf_counter() - policy_started
                    before_bytes = disk_bytes(facets)
                    before_objects = object_count(facets)
                    started = time.perf_counter()
                    if mode == "sequential":
                        results = [engine(
                            args.engine_bin, "project", repo, facet=spec["filter_hash"], head="main",
                            branch="main", mode="incremental"
                        ) for spec in selected]
                    else:
                        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(args.jobs, 8))) as pool:
                            results = list(pool.map(lambda spec: engine(
                                args.engine_bin, "project", repo, facet=spec["filter_hash"], head="main",
                                branch="main", mode="incremental"), selected))
                    elapsed = time.perf_counter() - started
                    if any(result[0] for result in results):
                        raise RuntimeError(f"{mode} incremental projection failed for K={k}")
                    if any("rebuilt=false" not in result[1] for result in results):
                        raise RuntimeError(f"{mode} incremental projection did not reuse a checkpoint for K={k}")
                    after_bytes = disk_bytes(facets)
                    after_objects = object_count(facets)
                    visible_paths = ["shared-500"] if scope == "in_scope" else []
                    outside_paths = ["hidden-only"]
                    visible_facets = visible_facets_for_path(
                        selected, "shared-500" if scope == "in_scope" else "hidden-only"
                    )
                    facet_specific_commits = commit_path_count(
                        repo, old_head, new_head, ["facet-000"]
                    )
                    row = {
                        "head_advance": delta,
                        "k": k,
                        "scope_series": scope,
                        "projection_mode": mode,
                        "projection_count": len(selected),
                        "wall_seconds": elapsed,
                        "policy_history_seconds": policy_seconds,
                        "objects_written": max(0, after_objects - before_objects),
                        "bytes_written": max(0, after_bytes - before_bytes),
                        "in_scope_commits": commit_path_count(repo, old_head, new_head, visible_paths) if visible_paths else 0,
                        "out_of_scope_commits": commit_path_count(repo, old_head, new_head, outside_paths),
                        "facet_specific_visible_commits": facet_specific_commits,
                        "visible_scope_facets": visible_facets,
                        "outside_scope_facets": k - visible_facets,
                        "head": new_head,
                    }
                    if mode == "sequential":
                        startup_started = time.perf_counter()
                        code, stdout, stderr, _ = engine(
                            args.engine_bin, "project", repo, facet=selected[0]["filter_hash"], head="main",
                            branch="main", mode="incremental"
                        )
                        if code:
                            raise RuntimeError(f"incremental startup probe failed: {stderr.strip()}")
                        if "rebuilt=false" not in stdout:
                            raise RuntimeError("incremental startup probe did not reuse a checkpoint")
                        row["process_startup_probe_seconds"] = time.perf_counter() - startup_started
                    else:
                        row["jobs"] = max(1, min(args.jobs, 8))
                    rows.append(row)
                    if progress:
                        progress("incremental_cell", rows)
                    # The next cell starts with every facet at the current main head. These
                    # projections are deliberately outside the timed cohort.
                    remaining = manifest["facets"][k:]
                    if remaining:
                        code, stdout, stderr, _ = engine(
                            args.engine_bin, "project-many", repo,
                            facets=",".join(spec["filter_hash"] for spec in remaining),
                            head="main", branch="main", mode="incremental"
                        )
                        if code or stdout.count("rebuilt=false") != len(remaining):
                            raise RuntimeError(f"untimed incremental catch-up failed for K={k}: {stderr.strip()}")
    return rows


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
    incremental_projection = None
    cold_rebuild = cold_rebuild_metrics()
    graph_seconds = 0.0
    if args.mode == "gateway-http":
        mode_status = "LIVE_GATEWAY"
        cold_rebuild["gateway_first_successful_read_seconds"] = args.gateway_first_read_seconds
        cold_rebuild["gateway_first_read_caller"] = args.gateway_first_read_caller
    maintenance_summary = aggregate_maintenance([])
    maintenance_settle = {"wait_seconds": 0.0, "end_reason": "not-run"}
    gateway_store_paths = None
    push_sequence = []
    grant_timings = {str(k): [] for k in PERMISSION_SIZES}
    revoke_timings = {str(k): [] for k in PERMISSION_SIZES}
    probes = collect_hidden_probes(out / "repo.git", manifest)

    def write_partial(status, rows=None, error=None):
        nonlocal incremental_projection
        if rows is not None:
            incremental_projection = rows
        payload = {
            "seed": manifest.get("seed"), "profile": args.profile, "mode": args.mode,
            "phase_status": status,
            "complete": False,
            "error": error,
            "metrics": {
                "mode_status": mode_status,
                "cold_rebuild": cold_rebuild,
                "incremental_projection": incremental_projection,
                "grant_timings_by_k": grant_timings,
                "revoke_timings_by_k": revoke_timings,
                "publication_evidence": publication_summary(push_sequence),
                "policy_drift": policy_drift(push_sequence),
                "clone_reports": clone_reports,
                "maintenance": maintenance_summary,
                "maintenance_settle": maintenance_settle,
            },
        }
        save_report(payload)

    def save_report(payload):
        dest = Path(args.report_out)
        dest.parent.mkdir(parents=True, exist_ok=True)
        temporary = dest.with_suffix(dest.suffix + ".partial")
        temporary.write_text(json.dumps(payload, indent=2) + "\n")
        temporary.replace(dest)

    write_partial("started")
    try:
        if args.mode == "engine-cli" and args.engine_bin:
            mode_status = "LIVE_ENGINE"
            rebuild_started = time.perf_counter()
            # The CLI consumes a pre-existing bare fixture, bypassing initial sync.
            code, _, error, graph_seconds = git([
                "--git-dir", str(out / "repo.git"), "commit-graph", "write",
                "--reachable", "--split", "--changed-paths",
            ])
            if code:
                raise RuntimeError(f"fixture commit graph failed: {error.strip()}")
            projected_hashes = {}
            workers = max(1, args.jobs)
            policy_started = time.perf_counter()
            code, _, error, _ = engine(args.engine_bin, "prepare-policy", out / "repo.git", head="main")
            if code:
                raise RuntimeError(f"policy history preparation failed: {error.strip()}")
            policy_seconds = time.perf_counter() - policy_started
            projection_started = time.perf_counter()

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
                cold_rebuild["one_facet_wall_seconds"] = elapsed
            if len(manifest["facets"]) > 1:
                with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                    for name, real_hash, elapsed in pool.map(project_one, manifest["facets"][1:]):
                        projected_hashes[name] = real_hash
                        engine_timings.append(elapsed)
            projection_seconds = time.perf_counter() - projection_started
            total_seconds = time.perf_counter() - rebuild_started
            cold_rebuild.update({
                "facet_count": len(manifest["facets"]),
                "workers": workers,
                "graph_write_seconds": graph_seconds,
                "policy_history_seconds": policy_seconds,
                "projection_wall_seconds": projection_seconds,
                "total_wall_seconds": total_seconds,
            })
            code, _, stderr, elapsed = engine(args.engine_bin, "sync", out / "repo.git", profile=args.profile)
            if code:
                raise RuntimeError(f"engine-bin sync hook failed: {stderr.strip()}")
            engine_timings.append(elapsed)
            facets = out / "facets.git"
            hidden = list(
                set(manifest.get("hidden_oids", []))
                | set(probes["full_blob"])
                | set(probes["hidden_tree"])
                | set(probes["hidden_ancestor_commit"])
            )
            check_targets = [
                projected_hashes.get(spec["name"], spec["filter_hash"])
                for spec in manifest["facets"]
                if spec.get("person") != "admin"
            ]
            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                for leaks, objects in pool.map(lambda h: namespace_leaks(facets, h, hidden), check_targets):
                    namespace_leak_count += leaks
                    namespace_objects += objects
            write_partial("cold_rebuild")
            incremental_projection = run_incremental_projection(args, out, work, manifest, write_partial)
            write_partial("engine_complete")
        if args.mode == "gateway-http":
            timings, gateway_leaks, gateway_store_paths = live_gateway_matrix(
                args.gateway_url, manifest, work, args.repeats, min(args.probe_count, 100000), probes,
                args.gateway_log, args.gateway_container, clone_reports=clone_reports,
                grant_timings=grant_timings, revoke_timings=revoke_timings,
                push_sequence=push_sequence, cold_rebuild=cold_rebuild, progress=write_partial)
            leak_count = gateway_leaks + namespace_leak_count
            if args.gateway_log and Path(args.gateway_log).is_file():
                if args.gateway_container:
                    if not gateway_store_paths:
                        raise RuntimeError("gateway store paths were not resolved before maintenance settle")
                    maintenance_settle = settle_gateway_maintenance(
                        args.gateway_container, args.gateway_log, gateway_store_paths
                    )
                elif args.gateway_storage:
                    gateway_store_paths = (
                        resolve_gateway_store(args.gateway_storage, "main.git"),
                        resolve_gateway_store(args.gateway_storage, "facets.git"),
                    )
                    maintenance_settle = settle_gateway_maintenance(
                        None, args.gateway_log, gateway_store_paths
                    )
                else:
                    maintenance_settle = {"wait_seconds": 0.0, "end_reason": "store-paths-unavailable"}
                maintenance_summary = aggregate_maintenance(
                    Path(args.gateway_log).read_text(errors="replace")
                )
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
        probe_summary = {
            "total_attempts": sum(r.get("probe_attempts", 0) for r in clone_reports),
            "leaks": sum(
                c.get("leaks", 0)
                for r in clone_reports
                for c in r.get("categories", {}).values()
            ),
            "available_targets": {k: len(v) for k, v in probes.items()},
            "categories": {},
        }
        for cat in ("full_blob", "abbreviated_oid", "hidden_ancestor_commit", "hidden_tree", "gitlink_commit", "multi_want"):
            probe_summary["categories"][cat] = {
                "attempts": sum(r.get("categories", {}).get(cat, {}).get("attempts", 0) for r in clone_reports),
                "leaks": sum(r.get("categories", {}).get(cat, {}).get("leaks", 0) for r in clone_reports),
            }
        # An HTTP fixture and the gateway's actual object stores are separate.
        cache = Path(args.gateway_storage) if args.gateway_storage else None
        store_container = args.gateway_container or None
        if store_container:
            if not gateway_store_paths:
                raise RuntimeError("gateway store paths were not resolved after the first request")
            main, facets = gateway_store_paths
            if not (store_exists(main, store_container) and store_exists(facets, store_container)):
                raise RuntimeError("gateway container storage must contain main.git and facets.git")
        else:
            main = cache / "main.git" if cache else out / "repo.git"
            facets = cache / "facets.git" if cache else out / "facets.git"
            if cache and not (main.is_dir() and facets.is_dir()):
                main = resolve_gateway_store(cache, "main.git")
                facets = resolve_gateway_store(cache, "facets.git")
            if cache and not (main.is_dir() and facets.is_dir()):
                raise RuntimeError("gateway storage must contain main.git and facets.git")
        main_bytes = disk_bytes(main, store_container)
        facets_bytes = disk_bytes(facets, store_container) if store_exists(facets, store_container) else 0
        info = main / "objects" / "info"
        metrics = {
            "p50_latency_seconds": percentile(timings, .50),
            "p95_latency_seconds": percentile(timings, .95),
            "p99_latency_seconds": percentile(timings, .99),
            "throughput_commands_per_second": len(timings) / sum(timings) if sum(timings) else 0.0,
            # macOS returns bytes, Linux returns KiB.
            "peak_rss_bytes": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * (1 if sys.platform == "darwin" else 1024),
            "cpu_seconds": resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime,
            "main_git_bytes": main_bytes,
            "facets_git_bytes": facets_bytes,
            "alternate_bytes": disk_bytes(facets / "objects" / "info", store_container)
            if store_exists(facets / "objects" / "info", store_container) else 0,
            "graph_bytes": (disk_bytes(info / "commit-graphs", store_container)
                            if store_exists(info / "commit-graphs", store_container) else 0),
            "packfile_count": pack_count(main, store_container),
            "facets_packfile_count": pack_count(facets, store_container)
            if store_exists(facets, store_container) else 0,
            "singleflight_queue_depth": 0,
            "projected_commits": manifest["total_commits"],
            "hidden_probe_budget": min(args.probe_count, 100000),
            "authorization_leaks": leak_count,
            "security_probes": probe_summary,
            "namespace_leaks": namespace_leak_count,
            "namespace_objects": namespace_objects,
            "engine_hook_timings_seconds": engine_timings,
            "engine_build_profile": "release" if args.engine_bin and "/release/" in str(args.engine_bin) else ("dev" if args.engine_bin else None),
            "graph_write_seconds": graph_seconds if engine_timings else None,
            "clone_reports": clone_reports,
            "grant_timings_by_k": grant_timings,
            "revoke_timings_by_k": revoke_timings,
            "grant_stats_by_k": summarize_k_timings(grant_timings),
            "revoke_stats_by_k": summarize_k_timings(revoke_timings),
            "first_permission_push": next((e for bucket in grant_timings.values() for e in bucket if e.get("cold")), None),
            "cold_permission_push_context": (
                "first permission push overall after the admin clone and root content push"
                if args.mode == "gateway-http" and args.gateway_first_read_seconds is not None else None
            ),
            "cold_rebuild": cold_rebuild,
            "incremental_projection": incremental_projection,
            "publication_evidence": publication_summary(push_sequence),
            "policy_drift": policy_drift(push_sequence),
            "peak_author": peak_author(push_sequence, maintenance_summary),
            "maintenance": maintenance_summary,
            "maintenance_settle": maintenance_settle,
            "invisible_advance_cmd_old_preserved": None,
            "stale_parent_refused": None,
            "mode_status": mode_status,
        }
        gates = {
            "zero_authorization_leaks": leak_count == 0,
            "all_security_probes_blocked": probe_summary["leaks"] == 0 and (
                mode_status != "LIVE_GATEWAY"
                or all(v["attempts"] > 0 for v in probe_summary["categories"].values())
            ),
            "live_gateway_clones_ok": mode_status != "LIVE_GATEWAY" or all(not r.get("error") for r in clone_reports),
            "live_gateway_pushes_ok": mode_status != "LIVE_GATEWAY" or all(
                e["returncode"] == 0 and e.get("transition_valid", True)
                for bucket in (*grant_timings.values(), *revoke_timings.values()) for e in bucket
            ),
            "500_facets": len(manifest["facets"]) == 500,
            "facets_repository_present": mode_status != "LIVE_ENGINE" or store_exists(facets, store_container),
            "facets_non_empty": mode_status != "LIVE_ENGINE" or namespace_objects > 0,
            "commit_count": manifest["total_commits"] >= (2000 if args.profile == "quick" else 200000 if args.profile == "month" else 2000000),
            "v1_fanout_targets": sorted({e["k"] for e in manifest["grant_revoke_events"]}) == [1, 10, 100, 500],
            "disk_under_60_percent_baseline": main_bytes + facets_bytes < int(20 * 1024**3 * .60),
        }
        metrics["gates"] = gates
        metrics["go_no_go"] = "FIXTURE_ONLY" if mode_status == "FIXTURE_ONLY" else ("GO" if all(gates.values()) else "NO-GO")
        report = {"seed": manifest["seed"], "profile": args.profile, "mode": args.mode,
                  "manifest": str(out / "manifest.json"), "phase_status": "complete", "metrics": metrics}
        report["complete"] = True
        save_report(report)
        return report
    except Exception as exc:
        write_partial("failed", error=str(exc))
        raise
    finally:
        shutil.rmtree(work, ignore_errors=True)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--out", required=True)
    p.add_argument("--profile", choices=("quick", "month", "year"), default="quick")
    p.add_argument("--mode", choices=("engine-cli", "gateway-http"), default="engine-cli")
    p.add_argument("--engine-bin")
    p.add_argument("--gateway-storage", help="gateway directory containing main.git and facets.git")
    p.add_argument("--gateway-container", help="container that owns --gateway-storage")
    p.add_argument("--gateway-log", help="gateway log captured during a gateway-http run")
    p.add_argument("--gateway-first-read-seconds", type=float)
    p.add_argument("--gateway-first-read-caller")
    p.add_argument("--gateway-url", "--gateway-base", dest="gateway_url")
    p.add_argument("--report-out", required=True)
    p.add_argument("--repeats", type=int, default=3)
    p.add_argument("--probe-count", type=int, default=100000)
    p.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    p.add_argument("--tmp-dir")
    args = p.parse_args()
    report = run(args)
    dest = Path(args.report_out)
    m = report["metrics"]
    md = dest.with_suffix(".md")
    lines = [f"# FacetEngine benchmark ({report['profile']})", "", f"Seed: `{report['seed']}`", "",
             f"Mode: **{m['mode_status']}**", f"Go/No-Go: **{m['go_no_go']}**", "",
             "| Metric | Value |", "| --- | ---: |"]
    for key in ("p50_latency_seconds", "p95_latency_seconds", "p99_latency_seconds",
                "throughput_commands_per_second", "peak_rss_bytes", "main_git_bytes",
                "facets_git_bytes", "packfile_count", "facets_packfile_count", "authorization_leaks"):
        lines.append(f"| {key} | {m[key]} |")
    lines += [
        "",
        "## Security probes",
        "",
        "| Category | Attempts | Leaks |",
        "| --- | ---: | ---: |",
    ]
    for cat, stats in m["security_probes"]["categories"].items():
        lines.append(f"| {cat} | {stats['attempts']} | {stats['leaks']} |")
    lines += ["", "## Fan-out timings", "", "```json", json.dumps({
        "grant": m["grant_timings_by_k"], "revoke": m["revoke_timings_by_k"],
        "grant_stats": m["grant_stats_by_k"], "revoke_stats": m["revoke_stats_by_k"],
        "first_permission_push": m["first_permission_push"],
        "policy_drift": m["policy_drift"], "peak_author": m["peak_author"],
    }, indent=2), "```"]
    lines += ["", "## Cold rebuild and incremental projection", "", "```json",
              json.dumps({"cold_rebuild": m["cold_rebuild"], "incremental_projection": m["incremental_projection"]}, indent=2), "```"]
    md.write_text("\n".join(lines) + "\n")
    print(json.dumps(report, indent=2))
    return 0 if m["go_no_go"] in ("GO", "FIXTURE_ONLY") else 1


if __name__ == "__main__":
    raise SystemExit(main())
