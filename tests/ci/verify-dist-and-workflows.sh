#!/usr/bin/env bash
# CI/CD and distribution packaging regression checks:
# 1. Shell syntax and shellcheck on dist/entrypoint.sh and dist/assemble.sh; every pin of
#    dist/versions.env is the default ARG of dist/Dockerfile and dist/Dockerfile.saas.
# 2. GitHub Actions workflow YAML invariants (docs/security/remediation-plan.md, A4 and § 9):
#    - every `uses:` is pinned to a 40-character commit SHA
#    - no `npm install -g` without an exact version
#    - every download-artifact with run-id requires permissions.actions == read
#    - workflow_run workflows are read-only, jobs are fully guarded, and cache chains stay read-only
#    - cd-e2e-live builds one tagged linux/amd64 image, runs endurance before live E2E, and records a marker
#    - no Docker build pushes to a public registry (push: true forbidden)
#    - `docker login` only writes to a private DOCKER_CONFIG removed at the end of the step
#    - ci.yml: plan, conditional shards, isolated ai-review, and final `ci` job on runners from the GITFACET_CI_RUNNER variable with
#      rust-toolchain, running every task of tests/ci/tasks.sh through Turborepo; the tasks hold the
#      security gates (cargo audit/deny, npm audit, trivy, actionlint, zizmor), test suites on the
#      image built once, SBOM and public export; no continue-on-error
#    - AI reviewer is isolated in its own job, stages trusted snapshots, and publishes in that job; the
#      OpenRouter key appears in the start step only, never at job or workflow level
#    - endurance suite in cd-e2e-live on the release image, before the live suite (gates deploys)
#    - live and SaaS delivery scope decisions fail closed on missing markers or uncertain comparisons
#    - cd-public-pr and cd-public-verify are manual workflow_dispatch only (publication suspended)
#    - publish-ci-runner publishes from main only, after its container test and scan
#    - the live scope is extracted from cd-e2e-live and exercised with a stubbed gh API
#    - the formal-kani lock, quiet-machine wait and proof schedule are exercised without Kani
#    - AI reviewer unit tests (scripts/ai-review/tests, standard library only)
#    - load campaign parsers, statistics and shell helpers (tests/facet-engine, tests/e2e/load; no container)
# 3. If VERIFY_DOCKER_IMAGE is set: container smoke tests (without GITACL_REPO, GITHUB_REPO URL
#    without .git, and hosted OIDC profile with OIDC_ORG_ID without ORG_DOMAIN or OIDC_AUDIENCES).
#    VERIFY_IMAGE_ONLY=1 runs only this part (the CI task `dist-checks`; parts 1 and 2 run in the
#    task `workflow-lint`, whose inputs are the workflows).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
cd "$REPO_ROOT"

if [ "${VERIFY_IMAGE_ONLY:-0}" != 1 ]; then

echo "=== 1. Shell syntax and shellcheck ==="
sh -n dist/entrypoint.sh dist/assemble.sh
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -s sh dist/entrypoint.sh dist/assemble.sh
  shellcheck -s bash tests/e2e/run-endurance.sh tests/e2e/test-run-endurance.sh
  shellcheck -s bash formal/scripts/verify-kani.sh formal/scripts/wait-for-quiet-machine.sh tests/ci/test-formal-kani.sh
fi
bash -n tests/e2e/run-endurance.sh tests/e2e/test-run-endurance.sh
bash tests/e2e/test-run-endurance.sh

echo "=== 1b. Pinned versions: dist/versions.env = default ARGs of both Dockerfiles ==="
python3 - <<'PY'
import pathlib, re
pins = dict(l.split("=", 1) for l in pathlib.Path("dist/versions.env").read_text().splitlines()
            if l.strip() and not l.lstrip().startswith("#"))
for f in ("dist/Dockerfile", "dist/Dockerfile.saas"):
    args = dict(re.findall(r"^ARG ([A-Z_]+)=(\S*)$", pathlib.Path(f).read_text(), re.M))
    for k, v in pins.items():
        assert args.get(k) == v, f"{f}: ARG {k}={args.get(k)} but dist/versions.env has {v}"
print("versions OK:", ", ".join(sorted(pins)))
PY

echo "=== 2. GitHub Actions workflow invariants ==="
if command -v actionlint >/dev/null 2>&1; then
  actionlint .github/workflows/*.yml
fi

WF_SCRIPTS=$(mktemp -d "${TMPDIR:-/tmp}/verify-workflows.XXXXXX")
export WF_SCRIPTS
trap 'rm -rf "$WF_SCRIPTS"' EXIT

python3 - <<'PY'
import base64, fnmatch, glob, gzip, json, os, pathlib, subprocess, zlib

def parse_yaml(path: str):
    def normalize_on(workflow):
        for alias in (True, "true"):
            if alias in workflow:
                workflow["on"] = workflow.pop(alias)
        return workflow

    try:
        import yaml  # type: ignore
        with open(path, encoding="utf-8") as f:
            return normalize_on(yaml.safe_load(f))
    except ImportError:
        out = subprocess.check_output(
            ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path],
            text=True,
        )
        return normalize_on(json.loads(out))

workflows = {pathlib.Path(p).name: parse_yaml(p) for p in sorted(glob.glob(".github/workflows/*.yml"))}
assert {"ci.yml", "cd-e2e-live.yml", "cd-saas.yml", "cd-public-pr.yml", "cd-public-verify.yml"}.issubset(workflows.keys()), workflows.keys()
assert not pathlib.Path(".github/workflows/cd-dist.yml").exists() and not pathlib.Path(".github/workflows/cd-demo.yml").exists()
assert not subprocess.check_output(["git", "ls-files", "dist/release"], text=True).strip()

# Legacy hosted-identity secrets must never return to any workflow.
for workflow_path in glob.glob(".github/workflows/*.yml"):
    workflow_text = pathlib.Path(workflow_path).read_text(encoding="utf-8")
    assert "CLERK_SECRET_KEY" not in workflow_text, f"{workflow_path}: legacy secret reference"
    assert "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY" not in workflow_text, f"{workflow_path}: legacy public key reference"

import re

# A workflow_run trigger is privileged. It must remain read-only at both workflow and job scope,
# including the broad write-all shorthand.
def write_permissions(perms):
    return perms == "write-all" or isinstance(perms, dict) and perms.get("contents") == "write"
for name, wf in workflows.items():
    trigger = wf.get("on") or {}
    if "workflow_run" not in trigger:
        continue
    assert not write_permissions(wf.get("permissions")), f"{name}: workflow_run workflow grants contents: write"
    for job_id, job in (wf.get("jobs") or {}).items():
        assert not write_permissions(job.get("permissions")), f"{name}:{job_id}: workflow_run job grants contents: write"

# A workflow started by workflow_run after another workflow_run-started one only gets read access to the Actions cache: `cache-to` fails its build.
wr = {wf.get("name"): ((wf.get("on") or {}).get("workflow_run") or {}).get("workflows") or [] for wf in workflows.values()}
for name, wf in workflows.items():
    if any(wr.get(up) for up in wr.get(wf.get("name"), [])):
        assert "cache-to:" not in pathlib.Path(".github/workflows", name).read_text(encoding="utf-8"), f"{name}: chained workflow_run cannot write the Actions cache"

SHA = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")
for name, wf in workflows.items():
    perms = wf.get("permissions") or {}
    text = pathlib.Path(".github/workflows", name).read_text(encoding="utf-8")
    for m in re.finditer(r"npm\s+(?:install|i)\b([^\n]*)", text):
        args = m.group(1)
        if re.search(r"(^|\s)(-g|--global)(\s|$)", args):
            pkgs = [a for a in args.split() if not a.startswith("-")]
            assert pkgs and all(re.search(r".@\d", p) for p in pkgs), (
                f"{name}: npm install -g without exact version: {m.group(0)}"
            )
    for job_id, job in (wf.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            uses = str(step.get("uses") or "")
            w = step.get("with") or {}
            if uses and not uses.startswith(("./", "docker://")):
                assert SHA.match(uses), f"{name}:{job_id}: action not pinned by SHA: {uses}"
            if uses.startswith("actions/download-artifact") and "run-id" in w:
                assert perms.get("actions") == "read", (
                    f"{name}:{job_id}: download-artifact with run-id requires permissions.actions == read"
                )
            if uses.startswith("docker/build-push-action"):
                assert w.get("push") is False, f"{name}:{job_id}: Docker push must remain false"
            # Self-hosted runners share ~/.docker/config.json between jobs, pull-request code included.
            assert not uses.startswith("docker/login-action"), f"{name}:{job_id}: docker/login-action writes to the shared Docker configuration"
            before_login, login, _ = str(step.get("run") or "").partition("docker login")
            for needle in ("DOCKER_CONFIG=$(mktemp -d", "export DOCKER_CONFIG\n", "trap 'rm -rf \"$DOCKER_CONFIG\"' EXIT\n"):
                assert not login or needle in before_login, f"{name}:{job_id}: docker login without a private DOCKER_CONFIG: missing {needle.strip()!r}"

GUARDS = (
    "github.event.workflow_run.event == 'push'",
    "github.event.workflow_run.head_branch == 'main'",
    "github.event.workflow_run.head_repository.full_name == github.repository",
)
def guarded(wf_name, job_id, job):
    cond = " ".join(str(job.get("if") or "").split())
    for g in GUARDS:
        assert g in cond, f"{wf_name}:{job_id}: missing guard '{g}'"

# Direct CI -> live workflow invariants. The workflow_run jobs must be fully guarded and read-only.
heavy_runner = "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}"
cd_amd64_runner = "${{ vars.GITFACET_CD_AMD64_RUNNER || vars.GITFACET_CD_RUNNER || 'ubuntu-latest' }}"
cd_runner = "${{ vars.GITFACET_CD_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}"
live_wf = workflows["cd-e2e-live.yml"]
live_on = live_wf.get("on") or {}
assert live_on.get("workflow_run", {}).get("workflows") == ["ci"]
assert live_on.get("workflow_run", {}).get("types") == ["completed"]
assert live_on.get("workflow_run", {}).get("branches") == ["main"]
assert live_wf.get("permissions") == {"actions": "read", "contents": "read"}
assert set(live_wf["jobs"]) == {"scope", "live"}
full_guards = GUARDS + ("github.event.workflow_run.conclusion == 'success'",)
def guarded_full(job_id, job):
    cond = " ".join(str(job.get("if") or "").split())
    for g in full_guards:
        assert g in cond, f"cd-e2e-live.yml:{job_id}: missing guard '{g}'"
for job_id, job in live_wf["jobs"].items():
    guarded_full(job_id, job)
    assert "contents: write" not in json.dumps(job)
assert "contents: write" not in json.dumps(live_wf)
live_scope = live_wf["jobs"]["scope"]
live = live_wf["jobs"]["live"]
cd_e2e_live = live_wf
assert live.get("runs-on") == cd_amd64_runner and int(live.get("timeout-minutes") or 0) >= 65
assert live.get("needs") in ("scope", ["scope"])
assert "needs.scope.outputs.ship == 'true'" in " ".join(str(live.get("if") or "").split())
live_steps = live.get("steps") or []
assert any(str(s.get("uses") or "").startswith("actions/checkout") and (s.get("with") or {}).get("persist-credentials") is False for s in live_steps)
builds = [s for s in live_steps if str(s.get("uses") or "").startswith("docker/build-push-action")]
assert len(builds) == 1 and (builds[0].get("with") or {}).get("push") is False
assert (builds[0].get("with") or {}).get("tags") == "git-acl-release:live"
assert "org.opencontainers.image.source=https://github.com/${{ github.repository }}" in json.dumps(builds[0])
assert "linux/amd64" in json.dumps(builds[0]) and "scope=git-acl-dist" in json.dumps(builds[0]), json.dumps(builds[0])
runs = "\n".join(str(s.get("run") or "") for s in live_steps)
assert runs.index("run-endurance.sh") < runs.index("run-cd-live-github.sh")
assert any(s.get("if") == "always()" for s in live_steps if "Reset test repository" in str(s.get("name")))
marker_steps = [s for s in live_steps if "marker" in str(s.get("name", "")).lower()]
assert len(marker_steps) == 2 and all(s.get("if") == "success()" for s in marker_steps)
assert max(live_steps.index(s) for s in marker_steps) > next(i for i,s in enumerate(live_steps) if "Reset test repository" in str(s.get("name")))
assert (live_wf.get("permissions") or {}).get("contents") != "write"
rust_cache = next(s for s in live_steps if str(s.get("uses") or "").startswith("Swatinem/rust-cache"))
assert (rust_cache.get("with") or {}).get("save-if") in (False, "false"), "cd-e2e-live: Rust cache read-only"

# SaaS and publication routing remain protected.
cd_saas = workflows["cd-saas.yml"]
guarded("cd-saas.yml", "gate", cd_saas["jobs"]["gate"])
assert cd_saas["jobs"]["build"].get("runs-on") == cd_runner
assert cd_saas["jobs"]["deploy-production"].get("runs-on") == cd_runner
cd_public_pr = workflows["cd-public-pr.yml"]
for wf_name in ("cd-public-pr.yml", "cd-public-verify.yml"):
    trig = workflows[wf_name].get("on") or {}
    assert set(trig) == {"workflow_dispatch"}, f"{wf_name}: publication suspended, workflow_dispatch only"
assert cd_public_pr["jobs"]["prepare"].get("runs-on") == heavy_runner
# CD routing keeps CPU-heavy build/test jobs configurable while deployment environments and
# package pushes remain on GitHub-hosted runners.
cd_e2e_live = workflows["cd-e2e-live.yml"]
assert cd_e2e_live["jobs"]["live"].get("runs-on") == cd_amd64_runner, "cd-e2e-live:live amd64 release runner"
cd_saas = workflows["cd-saas.yml"]
assert cd_saas["jobs"]["build"].get("runs-on") == cd_runner, "cd-saas:build M1 runner"
assert cd_saas["jobs"]["deploy-production"].get("runs-on") == cd_runner, "cd-saas:deploy-production M1 runner"
cd_public_pr = workflows["cd-public-pr.yml"]
# Publication to the public repository is suspended (owner decision, 2026-12-16): cd-public-pr and
# cd-public-verify start only by hand. Resuming means restoring their triggers and this check.
for wf_name in ("cd-public-pr.yml", "cd-public-verify.yml"):
    trig = workflows[wf_name].get("on") or {}
    assert set(trig) == {"workflow_dispatch"}, f"{wf_name}: publication suspended, workflow_dispatch only, found {sorted(trig)}"
assert cd_public_pr["jobs"]["prepare"].get("runs-on") == heavy_runner, "cd-public-pr:prepare heavy runner"

# Scanner archives must follow the runner architecture and stay in the per-job temporary directory.
for wf_name, job_id in (("ci.yml", "ci"), ("cd-public-pr.yml", "prepare")):
    job = workflows[wf_name]["jobs"][job_id]
    scanner_text = " ".join(str(step.get("run") or "") for step in job.get("steps") or []) + json.dumps(job)
    assert "TRIVY_SHA256_ARM64" in scanner_text and "ACTIONLINT_SHA256_ARM64" in scanner_text, (
        f"{wf_name}:{job_id}: missing ARM64 scanner checksum pins"
    )
    assert 'case "$(uname -m)"' in scanner_text and "aarch64|arm64" in scanner_text, (
        f"{wf_name}:{job_id}: missing architecture selection"
    )
    assert 'unsupported architecture: $(uname -m)' in scanner_text, f"{wf_name}:{job_id}: missing architecture guard"
    assert '"$RUNNER_TEMP/trivy.tgz"' in scanner_text and '"$RUNNER_TEMP/actionlint.tgz"' in scanner_text, (
        f"{wf_name}:{job_id}: scanner downloads must use RUNNER_TEMP"
    )
    assert "pipx install --force" in scanner_text, f"{wf_name}:{job_id}: zizmor must be force-installed"

ci_env = workflows["ci.yml"].get("env") or {}
public_env = workflows["cd-public-pr.yml"].get("env") or {}
assert ci_env.get("CI_HEAVY_RUNNER") == heavy_runner, "ci.yml: top-level CI_HEAVY_RUNNER env"
for k in ("TRIVY_SHA256", "TRIVY_SHA256_ARM64", "ACTIONLINT_SHA256", "ACTIONLINT_SHA256_ARM64"):
    for wf_name, wf_env in (("ci.yml", ci_env), ("cd-public-pr.yml", public_env)):
        val = str(wf_env.get(k) or "")
        assert re.fullmatch(r"[0-9a-f]{64}", val), f"{wf_name}: {k}={val!r} must be 64 lowercase hex chars"
for k in ("TRIVY_VERSION", "TRIVY_SHA256", "TRIVY_SHA256_ARM64", "ACTIONLINT_VERSION", "ACTIONLINT_SHA256", "ACTIONLINT_SHA256_ARM64", "ZIZMOR_VERSION"):
    assert ci_env.get(k) == public_env.get(k), f"scanner pin mismatch for {k}: ci.yml={ci_env.get(k)!r} vs cd-public-pr.yml={public_env.get(k)!r}"
assert ci_env["TRIVY_SHA256"] != ci_env["TRIVY_SHA256_ARM64"], "TRIVY_SHA256 must differ by architecture"
assert ci_env["ACTIONLINT_SHA256"] != ci_env["ACTIONLINT_SHA256_ARM64"], "ACTIONLINT_SHA256 must differ by architecture"
public_build = next(s for s in cd_public_pr["jobs"]["prepare"].get("steps") or [] if str(s.get("uses") or "").startswith("docker/build-push-action"))
public_cache_from = str((public_build.get("with") or {}).get("cache-from") or "")
assert "type=gha,scope=gitfacet-server-public${{ runner.arch == 'ARM64' && '-arm64' || '' }}" in public_cache_from, "cd-public-pr:prepare arch-scoped public cache"
assert "type=gha,scope=git-acl-dist${{ runner.arch == 'ARM64' && '-arm64' || '' }}" in public_cache_from, "cd-public-pr:prepare arch-scoped dist cache"

# publish-ci-runner.yml: only main publishes the managed runner image, and only once the job run
# inside that image and the scan have passed.
runner_wf = workflows["publish-ci-runner.yml"]
assert set(runner_wf["on"]) == {"push", "workflow_dispatch"} and runner_wf["on"]["push"]["branches"] == ["main"]
assert set(runner_wf["jobs"]) == {"publish"} and runner_wf["permissions"] == {"contents": "read"}
runner_job = runner_wf["jobs"]["publish"]
assert runner_job["if"] == "github.ref == 'refs/heads/main'" and runner_job["runs-on"] == heavy_runner
assert runner_job["permissions"] == {"contents": "read", "packages": "write"}
runner_steps = [str(s.get("run") or "") for s in runner_job["steps"]]
def runner_step(needle):
    found = [i for i, run in enumerate(runner_steps) if needle in run]
    assert len(found) == 1 and "if" not in runner_job["steps"][found[0]], f"publish-ci-runner.yml: one unconditional step with {needle!r}"
    return found[0]
assert max(runner_step("lib/ci-fly-e2e.test.ts"), runner_step("--exit-code 1")) < runner_step("docker push"), "publish-ci-runner.yml: test and scan before the push"
assert not any(s.get("continue-on-error") for s in runner_job["steps"]), "publish-ci-runner.yml: continue-on-error"
for k in ("TRIVY_VERSION", "TRIVY_SHA256", "TRIVY_SHA256_ARM64"):
    assert runner_wf["env"][k] == ci_env[k], f"publish-ci-runner.yml: {k} differs from ci.yml"

# ci.yml: one blocking Turborepo job and an isolated reviewer.
ci_wf = workflows["ci.yml"]
ci_jobs = ci_wf["jobs"]
assert set(ci_jobs) == {"ci", "ai-review"}, f"ci.yml: expected only ci and ai-review jobs, got {set(ci_jobs)}"
heavy_runner = "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}"
review_runner = "${{ vars.GITFACET_REVIEW_RUNNER || 'ubuntu-latest' }}"
assert review_runner != heavy_runner, "ci.yml: ai-review must stay isolated from the PR-code runner"
ci_job = ci_jobs["ci"]
review_job = ci_jobs["ai-review"]
assert ci_wf.get("permissions") == {"contents": "read"}
assert ci_job.get("name") == "ci" and ci_job.get("runs-on") == heavy_runner
assert ci_job.get("timeout-minutes") == 90
assert ci_job.get("permissions") == {"contents": "read"}
assert review_job.get("runs-on") == review_runner and review_job.get("timeout-minutes") == 60
assert review_job.get("permissions") == {"contents": "read", "pull-requests": "write"}
assert "github.event_name == 'pull_request'" in str(review_job.get("if") or "")

# The load campaign never uses a billed GitHub-hosted runner, not even as a fallback.
load_jobs = workflows["load.yml"]["jobs"]
assert set(load_jobs) == {"selection_guard", "p1_scenario", "engine_cli", "gateway_http"}
for job_id, job in load_jobs.items():
    expected = "${{ vars.GITFACET_CI_RUNNER }}" if job_id == "selection_guard" else "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER }}"
    assert job["runs-on"] == expected, f"load.yml:{job_id}: runs-on {job['runs-on']!r}"
    if job_id != "selection_guard":
        assert any("require-free-disk.sh" in str(s.get("run") or "") for s in job["steps"]), f"load.yml:{job_id}: no free disk check"

# Kani and the backups run on the self-hosted machine only: no billed GitHub-hosted fallback.
kani_wf = workflows["formal-kani.yml"]
events = kani_wf.get("on", kani_wf.get(True))
kani_paths = [".github/workflows/formal-kani.yml", "formal/**", "server/**"]
assert set(events) == {"pull_request", "push", "workflow_dispatch"}
assert events["pull_request"] == {"paths": kani_paths}, "formal-kani.yml: pull_request paths"
assert events["push"] == {"branches": ["main"], "paths": kani_paths}, "formal-kani.yml: push paths"
assert set(kani_wf["jobs"]) == {"formal-kani"}
kani_job = kani_wf["jobs"]["formal-kani"]
assert kani_job["runs-on"] == "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER }}"
assert kani_job["timeout-minutes"] == 90
for job_id, job in workflows["backup-postgres.yml"]["jobs"].items():
    assert job["runs-on"] == "${{ vars.GITFACET_CD_RUNNER || vars.GITFACET_CI_RUNNER }}", f"backup-postgres.yml:{job_id}: runner"
    # A dump killed halfway must not survive in /tmp on the persistent machine.
    for step in job["steps"]:
        if "run" in step:
            assert step["env"].get("TMPDIR") == "${{ runner.temp }}", f"backup-postgres.yml:{job_id}: TMPDIR"
assert kani_wf["permissions"] == kani_job["permissions"] == {"contents": "read"}
verify_steps = [s for s in kani_job["steps"] if "formal/scripts/verify-kani.sh" in str(s.get("run"))]
assert len(verify_steps) == 1 and not verify_steps[0].get("if"), "formal-kani.yml: the proofs always run"
assert verify_steps[0]["run"].splitlines()[-1] == "bash formal/scripts/verify-kani.sh"
# Behaviour checked by test-formal-kani.sh.
(pathlib.Path(os.environ["WF_SCRIPTS"]) / "formal-kani-verify.sh").write_text(verify_steps[0]["run"], encoding="utf-8")
kani_text = json.dumps(kani_job)
for needle in ("KANI_SHA256_ARM64", "sha256sum --strict", "wait-for-quiet-machine.sh", "kani-v2-"):
    assert needle in kani_text, f"formal-kani.yml missing {needle}"
# One lock, on descriptor 9, that waits 50 minutes at most. Only test-formal-kani.sh shortens the wait.
kani_run = verify_steps[0]["run"]
kani_lock = re.search(r'^ *if ! flock (?:-w|--timeout) "\$\{KANI_LOCK_TIMEOUT_SECONDS:-3000\}" 9; then$', kani_run, re.M)
assert kani_lock and len(re.findall(r"\bflock\b", kani_run)) == 1, "formal-kani.yml: one lock on descriptor 9, bounded to 3000 seconds"
assert json.dumps(kani_wf).count("KANI_LOCK_TIMEOUT_SECONDS") == 1, "formal-kani.yml: the lock timeout must keep its default"
for needle in ("apt-get", "wait-for-quiet-machine.sh", "verify-kani.sh"):
    assert kani_lock.end() < kani_run.index(needle), f"formal-kani.yml: {needle} must run under the lock"
kani_runs = [str(s.get("run") or "") for s in kani_job["steps"]]
disk_checks = [i for i, run in enumerate(kani_runs) if "require-free-disk.sh" in run]
assert len(disk_checks) == 1 and "if" not in kani_job["steps"][disk_checks[0]], "formal-kani.yml: one unconditional free disk check"
assert disk_checks[0] < min(i for i, s in enumerate(kani_job["steps"]) if "rust-toolchain@" in s.get("uses", "") or "KANI_HOME" in kani_runs[i]), (
    "formal-kani.yml: check the free disk space before installing Rust and Kani")
# Another runner of the same machine may be using the shared Rust toolchains.
for name in ("KANI_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR"):
    assert kani_job["env"][name].startswith("${{ github.workspace }}/"), f"formal-kani.yml: {name} must stay in the workspace"
assert "toolchain uninstall" not in kani_text, "formal-kani.yml: never uninstall a toolchain by name"
for step in kani_job["steps"]:
    if step.get("uses", "").startswith("actions/cache/save@"):
        assert "github.event_name == 'push' && github.ref == 'refs/heads/main'" in step.get("if", "")

for workflow, jobs in (("ci.yml", ci_jobs), ("formal-kani.yml", kani_wf["jobs"])):
    for job_id, job in jobs.items():
        assert job.get("continue-on-error") in (None, False), f"{workflow}:{job_id} continue-on-error"
        for step in job.get("steps") or []:
            assert step.get("continue-on-error") in (None, False), f"{workflow}:{job_id}: step continue-on-error"
            if str(step.get("uses") or "").startswith("actions/checkout"):
                assert (step.get("with") or {}).get("persist-credentials") is False, f"{workflow}:{job_id}: checkout credentials"
            assert "${{" not in str(step.get("run") or ""), f"{workflow}:{job_id}: direct interpolation in run"
            uses = str(step.get("uses") or "")
            if uses and not uses.startswith(("./", "docker://")):
                assert SHA.match(uses), f"{workflow}:{job_id}: action not pinned by SHA: {uses}"

ci_text = json.dumps(ci_job)
review_text = json.dumps(review_job)
for needle in (
    "bash tests/ci/tasks.sh install-scripts", "npm ci --prefer-offline --ignore-scripts", "bash tests/ci/tasks.sh prereqs",
    "./node_modules/.bin/turbo run --help", "--cache-dir", "GITFACET_TURBO_CACHE_DIR", "TURBO_CACHE_DIR",
    "turbo run", "--concurrency=20", "--log-order=grouped", "--output-logs=new-only", "--summarize", "--continue",
    "--cache=local:r", "--cache=local:rw", "-mtime +14 -delete",
    "actions/cache/restore", "actions/cache/save", "runner.os", "runner.arch",
    "/ci-cache/turbo", "docker buildx create", "--driver remote", "docker buildx rm", "docker/setup-buildx-action",
    "CI_BUILDKIT_CACHE_WRITE", "GITHUB_STEP_SUMMARY", "Task | Status | Cache | Duration", "actions/upload-artifact",
    '"name": "sbom"', '"retention-days": 90',
):
    assert needle in ci_text, f"ci.yml:ci missing {needle}"
for needle in (
    "OPENROUTER_API_KEY", "ai-review-stage", "ai-review-start", "scripts/ai-review/review.py",
    "scripts/ai-review/review-agent.md", "github.event.pull_request.base.sha", "git show",
):
    assert needle in review_text, f"ci.yml:ai-review missing {needle}"
start_steps = [s for s in review_job.get("steps") or [] if s.get("id") == "ai-review-start"]
assert len(start_steps) == 1 and "OPENROUTER_API_KEY" in json.dumps(start_steps[0].get("env") or {})
assert all("OPENROUTER_API_KEY" not in json.dumps(s) for s in review_job.get("steps") or [] if s not in start_steps)

# The task graph remains complete, strict, and independent because one Turborepo invocation owns the run.
tasks_text = pathlib.Path("tests/ci/tasks.sh").read_text(encoding="utf-8")
all_tasks = subprocess.check_output(["bash", "tests/ci/tasks.sh", "list"], text=True).split() + ["sbom"]
turbo_tasks = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8"))["tasks"]
scripts = json.loads(pathlib.Path("package.json").read_text(encoding="utf-8"))["scripts"]
assert set(turbo_tasks) == set(all_tasks), "turbo.json task graph mismatch"
assert "tests/e2e/**" in turbo_tasks["dist-checks"]["inputs"], (
    "turbo.json:dist-checks must invalidate when the endurance harness changes"
)
for t in all_tasks:
    assert scripts.get(t) == f"bash tests/ci/tasks.sh run {t}", f"package.json script {t}"
    assert re.search(rf"^task_{re.escape(t)}\(\)", tasks_text, re.M), f"task_{t} missing"
    assert not turbo_tasks[t].get("dependsOn"), f"turbo.json:{t}: one-job tasks must be independent"
uncached = subprocess.check_output(["bash", "tests/ci/tasks.sh", "uncached"], text=True).split()
for t, cfg in turbo_tasks.items():
    if "cache" in cfg:
        assert t in uncached and cfg["cache"] is False, f"turbo.json:{t}: only UNCACHED_TASKS may set cache"
turbo_cfg = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8"))
assert turbo_cfg.get("envMode") == "strict", "turbo.json: envMode must be strict"
assert "CI_HEAVY_RUNNER" in (turbo_cfg.get("globalEnv") or []), "turbo.json: CI_HEAVY_RUNNER must invalidate task hashes on runner switch"
shared_env = turbo_cfg.get("globalPassThroughEnv", []) + turbo_cfg.get("globalEnv", [])
owner = {}
for t, cfg in turbo_tasks.items():
    for v in cfg.get("passThroughEnv", []) + cfg.get("env", []):
        assert "*" not in v, f"turbo.json:{t}: per-task variable {v} must be exact"
        assert not any(fnmatch.fnmatchcase(v, g) for g in shared_env), f"turbo.json:{t}: {v} leaked globally"
        if v in cfg.get("passThroughEnv", []):
            assert owner.setdefault(v, t) == t, f"turbo.json: {v} passed to both {owner[v]} and {t}"
published = subprocess.check_output(["bash", "tests/ci/tasks.sh", "published"], text=True).split()
assert "sbom" in published, "tests/ci/tasks.sh: sbom is published"
lockfiles = set(subprocess.check_output(["git", "ls-files", "*package-lock.json", "package-lock.json"], text=True).split())
assert all(f in tasks_text for f in lockfiles), f"LOCKFILES missing {sorted(lockfiles)}"
all_ci_text = json.dumps(ci_wf) + tasks_text
for needle in ("cargo audit", "cargo deny", "npm audit", "trivy config", "actionlint", "zizmor", "run-security.sh", "trivy image --exit-code 1", "--scanners secret", "cyclonedx", "verify-public-export.sh", "e2e-load-1", "e2e-load-2", "e2e-load-3", "e2e-security-1", "e2e-security-2", "CI_BUILDKIT_CACHE_WRITE", "cache-from", "ignore-error=true"):
    assert needle in all_ci_text, f"ci.yml/tasks: missing {needle}"

public_prepare = workflows["cd-public-pr.yml"]["jobs"]["prepare"]
public_rust = [s for s in public_prepare.get("steps") or [] if str(s.get("uses") or "").startswith("Swatinem/rust-cache")]
assert len(public_rust) == 1 and (public_rust[0].get("with") or {}).get("shared-key") == "rust-server-cli"
assert (public_rust[0].get("with") or {}).get("save-if") in (False, "false")

# AI reviewer: isolated job, immutable base-commit snapshots, and fail-open start.
review = ci_jobs["ai-review"]
assert review.get("permissions") == {"contents": "read", "pull-requests": "write"}
assert review.get("if") == "github.event_name == 'pull_request'"
review_steps = review.get("steps") or []
stage_step = next(s for s in review_steps if s.get("id") == "ai-review-stage")
start_step = next(s for s in review_steps if s.get("id") == "ai-review-start")
publish_step = next(s for s in review_steps if "publish" in str(s.get("name") or ""))
assert publish_step.get("if") == "${{ !cancelled() && github.event_name == 'pull_request' }}"
review_json = json.dumps(review)
assert "OPENROUTER_API_KEY" not in json.dumps(ci_wf.get("env") or {})
key_steps = [s for s in review_steps if "secrets.OPENROUTER_API_KEY" in json.dumps(s)]
assert len(key_steps) == 1 and key_steps[0].get("id") == "ai-review-start"
stage_run = str(stage_step.get("run") or "")
assert '/usr/bin/git show "$REVIEW_BASE_SHA:scripts/ai-review/review.py"' in stage_run
assert '/usr/bin/git show "$REVIEW_BASE_SHA:scripts/ai-review/review-agent.md"' in stage_run
assert "review_py_gzip_b64<<AI_REVIEW_SOURCE" in stage_run and "review_agent_gzip_b64<<AI_REVIEW_PROMPT" in stage_run
assert all(x in stage_run for x in ("review_repo=", "review_pr=", "review_head=", "/usr/bin/gzip -c", "/usr/bin/base64 -w0"))
assert stage_step.get("if") == "github.event_name == 'pull_request'"
start_run = str(start_step.get("run") or "")
assert "/usr/bin/base64 --decode" in start_run and "/usr/bin/gzip --decompress" in start_run
assert "/usr/bin/python3 -I \"$REVIEW_SOURCE/review.py\" start --work \"$REVIEW_WORK\" --prompt \"$REVIEW_SOURCE/review-agent.md\"" in start_run
assert all(x in start_run for x in ("write_start_error", "/usr/bin/openssl genrsa 2048", "review_result_public_key", 'REVIEW_RESULT_PRIVATE_KEY="$review_private_key_b64"', "emit_review_output review_status", "emit_review_output review_deadline", "emit_review_output review_pid", "exit 0"))
publish_run = str(publish_step.get("run") or "")
assert "/usr/bin/env -i" in publish_run and "/usr/bin/setsid /usr/bin/env -i" in publish_run
assert "/usr/bin/python3 -I - publish --work \"$REVIEW_WORK\"" in publish_run
assert "git show" not in publish_run and "git cat-file" not in publish_run and "state.json" not in publish_run
assert 'REVIEW_RESULT_PUBLIC_KEY="$REVIEW_RESULT_PUBLIC_KEY"' in publish_run
assert set((publish_step.get("env") or {})) == {
    "GH_TOKEN", "REVIEW_WORK", "TRUSTED_REVIEW_GZIP_B64", "TRUSTED_REVIEW_REPO", "TRUSTED_REVIEW_PR", "TRUSTED_REVIEW_HEAD",
    "TRUSTED_REVIEW_STATUS", "TRUSTED_REVIEW_SKIP", "TRUSTED_REVIEW_MESSAGE", "TRUSTED_REVIEW_DEADLINE", "TRUSTED_REVIEW_PID",
    "TRUSTED_REVIEW_MODEL", "TRUSTED_REVIEW_MAX_SECONDS", "REVIEW_RESULT_PUBLIC_KEY", "PATH", "GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL",
    "GIT_PAGER", "GITHUB_EVENT_PATH", "BASH_ENV", "ENV", "LD_PRELOAD", "LD_LIBRARY_PATH", "PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP"
}
assert (publish_step.get("env") or {}).get("PATH") == "/usr/bin:/bin"
assert (publish_step.get("env") or {}).get("BASH_ENV") == "/dev/null"
assert (publish_step.get("env") or {}).get("REVIEW_RESULT_PUBLIC_KEY") == "${{ steps.ai-review-start.outputs.review_result_public_key }}"
for output_name, env_name in {"review_repo":"TRUSTED_REVIEW_REPO", "review_pr":"TRUSTED_REVIEW_PR", "review_head":"TRUSTED_REVIEW_HEAD"}.items():
    assert (publish_step.get("env") or {}).get(env_name) == f"${{{{ steps.ai-review-stage.outputs.{output_name} }}}}"
for output_name, env_name in {"review_status":"TRUSTED_REVIEW_STATUS", "review_skip":"TRUSTED_REVIEW_SKIP", "review_message":"TRUSTED_REVIEW_MESSAGE", "review_deadline":"TRUSTED_REVIEW_DEADLINE", "review_pid":"TRUSTED_REVIEW_PID", "review_model":"TRUSTED_REVIEW_MODEL", "review_max_seconds":"TRUSTED_REVIEW_MAX_SECONDS"}.items():
    assert (publish_step.get("env") or {}).get(env_name) == f"${{{{ steps.ai-review-start.outputs.{output_name} }}}}"
assert start_step.get("env", {}).get("TRUSTED_REVIEW_GZIP_B64") == "${{ steps.ai-review-stage.outputs.review_py_gzip_b64 }}"
assert start_step.get("env", {}).get("TRUSTED_REVIEW_AGENT_GZIP_B64") == "${{ steps.ai-review-stage.outputs.review_agent_gzip_b64 }}"
assert "REVIEW_RESULT_PRIVATE_KEY" not in (start_step.get("env") or {})
# A corrupt runner output must become reviewer state and leave start successful.
print("=== 2e. Reviewer start decode failure is fail-open for the task suite ===")
start_probe = pathlib.Path(os.environ["WF_SCRIPTS"]) / "start-decode-failure"
start_probe.mkdir()
(start_probe / "source").mkdir()
event = start_probe / "event.json"
event.write_text(json.dumps({
    "repository": {"full_name": "owner/repo"},
    "pull_request": {"number": 7, "head": {"sha": "a" * 40}, "base": {"sha": "b" * 40}},
}), encoding="utf-8")
start_work = start_probe / "work"
start_env = {
    "PATH": "/usr/bin:/bin",
    "HOME": str(start_probe),
    "REVIEW_SOURCE": str(start_probe / "source"),
    "REVIEW_WORK": str(start_work),
    "TRUSTED_REVIEW_GZIP_B64": "not-base64",
    "TRUSTED_REVIEW_AGENT_GZIP_B64": "not-base64",
    "GITHUB_EVENT_PATH": str(event),
    "GITHUB_OUTPUT": str(start_probe / "output"),
    "OPENROUTER_API_KEY": "test-only",
}
probe = subprocess.run(["bash", "-c", start_run], env=start_env, capture_output=True, text=True)
assert probe.returncode == 0, probe.stderr
failed_state = json.loads((start_work / "state.json").read_text(encoding="utf-8"))
assert failed_state["status"] == "error", failed_state
assert failed_state["message"] == "could not decode the trusted reviewer captured before CI tasks", failed_state
assert failed_state["repo"] == "owner/repo" and failed_state["pr"] == 7, failed_state

review_source_text = pathlib.Path("scripts/ai-review/review.py").read_text(encoding="utf-8")
assert "REVIEW_BOOTSTRAP" in review_source_text and "TRUSTED_SOURCE_ENV" in review_source_text
assert "str(Path(__file__).resolve()), MATCH_COMMAND" not in review_source_text
assert 'str(Path(__file__).resolve()), "review"' not in review_source_text
assert "TRUSTED_PROMPT_ENV" in review_source_text and "decode_snapshot(prompt_snapshot" in review_source_text
assert "RESULT_PRIVATE_ENV" in review_source_text and "RESULT_PUBLIC_ENV" in review_source_text
assert "_openssl_sign" in review_source_text and "_openssl_verify" in review_source_text
assert '"-keyform", "DER"' in review_source_text, "ai-review: RSA verification must parse the captured DER public key"
assert "result.sig" in review_source_text

# The runner output is well below GitHub's 1 MiB per-job output budget. Keep this assertion close
# to the workflow contract so a future reviewer growth cannot silently truncate the snapshot.
review_source_bytes = pathlib.Path("scripts/ai-review/review.py").read_bytes()
review_prompt_bytes = pathlib.Path("scripts/ai-review/review-agent.md").read_bytes()
snapshot_values = [base64.b64encode(gzip.compress(data)) for data in (review_source_bytes, review_prompt_bytes)]
snapshot_size = sum(len(value) for value in snapshot_values)
# GitHub stores each output in the job output file, then injects it as one environment string into
# start/publish. Keep every value below Linux's 128 KiB MAX_ARG_STRLEN with ample margin, as well
# as keeping the combined job output below GitHub's 1 MiB budget.
assert all(len(value) < 120_000 for value in snapshot_values), (
    f"ai-review: an immutable environment snapshot exceeds the safe 120 KiB limit "
    f"({[len(value) for value in snapshot_values]})"
)
assert snapshot_size < 1_000_000, f"ai-review: immutable source outputs exceed 1 MiB ({snapshot_size} bytes)"

# The publish source is a runner output captured before tasks. Replacing the loose Git object after
# the capture must not change the bytes that the final step decodes. This is an executable proof
# against the failure mode where `git show` is deferred until after pull-request tasks run.
print("=== 2d. Trusted reviewer capture survives Git object-store tampering ===")
falsify = pathlib.Path(os.environ["WF_SCRIPTS"]) / "falsify-review-store"
subprocess.run(["git", "init", "-q", str(falsify)], check=True)
subprocess.run(["git", "-C", str(falsify), "config", "user.email", "ci@example.invalid"], check=True)
subprocess.run(["git", "-C", str(falsify), "config", "user.name", "CI test"], check=True)
trusted_file = falsify / "review.py"
trusted_file.write_text("trusted reviewer source\n", encoding="utf-8")
trusted_prompt_file = falsify / "review-agent.md"
trusted_prompt_file.write_text("trusted review prompt\n", encoding="utf-8")
subprocess.run(["git", "-C", str(falsify), "add", "review.py", "review-agent.md"], check=True)
subprocess.run(["git", "-C", str(falsify), "commit", "-qm", "trusted"], check=True)
base = subprocess.check_output(["git", "-C", str(falsify), "rev-parse", "HEAD"], text=True).strip()
blob = subprocess.check_output(["git", "-C", str(falsify), "rev-parse", "HEAD:review.py"], text=True).strip()
prompt_blob = subprocess.check_output(["git", "-C", str(falsify), "rev-parse", "HEAD:review-agent.md"], text=True).strip()
object_path = falsify / ".git" / "objects" / blob[:2] / blob[2:]
captured = base64.b64encode(gzip.compress(trusted_file.read_bytes())).decode("ascii")
captured_prompt = base64.b64encode(gzip.compress(trusted_prompt_file.read_bytes())).decode("ascii")
object_path.unlink()
object_path.write_bytes(zlib.compress(b"blob 14\x00forged source\n"))
prompt_path = falsify / ".git" / "objects" / prompt_blob[:2] / prompt_blob[2:]
prompt_path.unlink()
prompt_path.write_bytes(zlib.compress(b"blob 14\x00forged prompt\n"))
tampered = subprocess.check_output(["git", "-C", str(falsify), "show", f"{base}:review.py"], text=True)
assert tampered == "forged source\n", tampered
tampered_prompt = subprocess.check_output(["git", "-C", str(falsify), "show", f"{base}:review-agent.md"], text=True)
assert tampered_prompt == "forged prompt\n", tampered_prompt
published = gzip.decompress(base64.b64decode(captured)).decode("utf-8")
assert published == "trusted reviewer source\n", published
published_prompt = gzip.decompress(base64.b64decode(captured_prompt)).decode("utf-8")
assert published_prompt == "trusted review prompt\n", published_prompt

# Behaviour of the detection scripts is checked below on a scratch repository.
out = pathlib.Path(os.environ["WF_SCRIPTS"])
scope_step = [s for s in live_scope["steps"] if s.get("id") == "scope"]
assert scope_step, "cd-e2e-live:scope step"
(out / "cd-e2e-live-scope.sh").write_text(str(scope_step[0]["run"]), encoding="utf-8")

cd_saas_jobs = workflows["cd-saas.yml"]["jobs"]
assert "gate" in cd_saas_jobs, "cd-saas.yml: missing gate job"
saas_gate_step = [s for s in cd_saas_jobs["gate"]["steps"] if s.get("id") == "gate"]
assert saas_gate_step, "cd-saas.yml:gate gate step"
saas_gate_run = str(saas_gate_step[0]["run"])
assert "actions/artifacts?name=" in saas_gate_run, "cd-saas.yml:gate must query deployed marker artifacts"
assert "deployed-saas-production" in saas_gate_run and "deployed-saas-staging" in saas_gate_run, "cd-saas.yml:gate must check staging and production markers"
assert '.path == ".github/workflows/cd-saas.yml"' in saas_gate_run, "cd-saas.yml:gate must verify cd-saas workflow provenance"
assert "/jobs" not in saas_gate_run, "cd-saas.yml:gate must avoid N+1 /jobs scans"
for job_id, marker_name, require_no_e2e in (
    ("smoke-staging", "deployed-saas-staging", True),
    ("e2e-staging", "deployed-saas-staging", False),
    ("verify-production", "deployed-saas-production", False),
):
    job = cd_saas_jobs[job_id]
    needs = job.get("needs") if isinstance(job.get("needs"), list) else [job.get("needs")]
    assert "gate" in needs, f"cd-saas.yml:{job_id}: must need gate to access needs.gate.outputs.sha"
    steps = job.get("steps") or []
    m_idx = [i for i, s in enumerate(steps) if s.get("id") == "marker"]
    u_idx = [i for i, s in enumerate(steps) if str(s.get("uses") or "").startswith("actions/upload-artifact") and (s.get("with") or {}).get("name") == marker_name]
    assert m_idx and u_idx and m_idx[0] < u_idx[0], f"cd-saas.yml:{job_id}: missing marker record/upload steps"
    if job_id == "e2e-staging":
        reset_idx = [i for i, s in enumerate(steps) if s.get("name") == "Reset test repositories"]
        assert reset_idx and reset_idx[0] < m_idx[0], "cd-saas.yml:e2e-staging: marker must run after Reset test repositories"
    m_step, u_step = steps[m_idx[0]], steps[u_idx[0]]
    assert m_step.get("continue-on-error") is True, f"cd-saas.yml:{job_id}: marker record must not trigger rollback on failure"
    m_if = " ".join(str(m_step.get("if") or "").split())
    assert "success()" in m_if and "github.event_name == 'workflow_run'" in m_if
    assert (m_step.get("env") or {}).get("SHA") == "${{ needs.gate.outputs.sha }}"
    assert u_step.get("continue-on-error") is True, f"cd-saas.yml:{job_id}: marker upload must not trigger rollback on failure"
    u_if = " ".join(str(u_step.get("if") or "").split())
    assert "success()" in u_if and "github.event_name == 'workflow_run'" in u_if and "steps.marker.outputs.recorded == 'true'" in u_if
    if require_no_e2e:
        assert "vars.STAGING_E2E_ENABLED != 'true'" in m_if and "vars.STAGING_E2E_ENABLED != 'true'" in u_if
    assert (u_step.get("with") or {}).get("if-no-files-found") == "error"
assert "needs.gate.outputs.changed == 'true'" in " ".join(str(cd_saas_jobs["build"].get("if") or "").split())
assert "needs.gate.outputs.changed == 'true'" in " ".join(str(cd_saas_jobs["deploy-staging"].get("if") or "").split())
assert "needs.smoke-staging.result == 'success'" in " ".join(str(cd_saas_jobs["deploy-production"].get("if") or "").split())
(out / "cd-saas-gate.sh").write_text(saas_gate_run, encoding="utf-8")

# Runner release: only the two publishing jobs can write anywhere, and they run no repository code.
release_runner = workflows["release-runner.yml"]
rr_jobs = release_runner["jobs"]
rr_write = {"publish": {}, "publish-image": {"packages": "write"}}
assert release_runner.get("permissions") == {"contents": "read"}
assert (release_runner.get("on") or {}).get("push") == {"tags": ["runner-v*"]}
assert set(release_runner["on"]) == {"push", "workflow_dispatch"}
assert set(rr_jobs) == {"version", "build", "image", "package"} | set(rr_write)
for job_id, job in rr_jobs.items():
    assert job.get("permissions") == rr_write.get(job_id, {"contents": "read"}), f"release-runner:{job_id}: permissions"
    checkouts = [s for s in job["steps"] if str(s.get("uses") or "").startswith("actions/checkout")]
    assert not (checkouts and job_id in rr_write), f"release-runner:{job_id}: a publishing job must not check out code"
    assert all((s.get("with") or {}).get("persist-credentials") is False for s in checkouts), f"release-runner:{job_id}: checkout credentials"
    assert ("secrets." in json.dumps(job)) == (job_id == "publish"), f"release-runner:{job_id}: secrets"
assert rr_jobs["publish"].get("environment") == "cli-release"
assert "image" in rr_jobs["publish"]["needs"] and "publish" in rr_jobs["publish-image"]["needs"]
rr_publish = "\n".join(str(s.get("run") or "") for s in rr_jobs["publish"]["steps"])
# install.sh of the CLI follows the latest release of the same repository.
assert "--latest=false" in rr_publish, "release-runner: a runner release must not become the latest one"
assert "--clobber" not in rr_publish, "release-runner: a published version is never replaced"

# The runner image builds from the same pinned bases as the distributable image.
def pins(path, pattern):
    return dict(re.findall(pattern, pathlib.Path(path).read_text(encoding="utf-8"), re.M))
versions_env = pins("dist/versions.env", r"^([A-Z_]+)=(\S+)$")
runner_pins = pins("deploy/runner/Dockerfile", r"^ARG ([A-Z_]+)=(\S+)$")
assert set(runner_pins) == {"RUST_TAG", "RUST_DIGEST", "ALPINE_TAG", "ALPINE_DIGEST"}, sorted(runner_pins)
for key, value in runner_pins.items():
    assert versions_env.get(key) == value, f"deploy/runner/Dockerfile: {key} differs from dist/versions.env"

print("Workflow invariants OK:", sorted(workflows.keys()))
PY

echo "=== 2b. Live scope (extracted script, stubbed gh) ==="
mkdir -p "$WF_SCRIPTS/bin" "$WF_SCRIPTS/scope-zips"
cat >"$WF_SCRIPTS/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
url="${2:-$1}"
[ "${STUB_FAIL:-0}" = 1 ] && { echo "stub gh: API error" >&2; exit 1; }
default_runs='{"workflow_runs":[]}'
default_artifacts='{"artifacts":[]}'
default_run='{"path":".github/workflows/cd-e2e-live.yml","event":"workflow_run","head_branch":"main","conclusion":"success","repository":{"full_name":"o/r"},"head_repository":{"full_name":"o/r"}}'
default_compare='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/readme.md"}]}'
case "$url" in
  *actions/workflows/cd-e2e-live.yml/runs*)
    [ "${STUB_FAIL_RUNS:-0}" = 1 ] && { echo "stub gh: runs API error" >&2; exit 1; }
    printf '%s' "${STUB_RUNS:-$default_runs}" ;;
  *actions/artifacts?name*)
    [ "${STUB_FAIL_ARTIFACTS:-0}" = 1 ] && { echo "stub gh: artifacts API error" >&2; exit 1; }
    printf '%s' "${STUB_ARTIFACTS:-$default_artifacts}" ;;
  *actions/artifacts/*/zip)
    [ "${STUB_FAIL_ARTIFACT_ZIP:-0}" = 1 ] && { echo "stub gh: artifact API error" >&2; exit 1; }
    artifact_id=${url#*actions/artifacts/}; artifact_id=${artifact_id%/zip}; var=STUB_ZIP_$artifact_id
    cat "${!var:-${STUB_ZIP:?}}" ;;
  *actions/runs/*/artifacts)
    [ "${STUB_FAIL_ARTIFACTS:-0}" = 1 ] && { echo "stub gh: artifacts API error" >&2; exit 1; }
    printf '%s' "${STUB_ARTIFACTS:-$default_artifacts}" ;;
  *actions/runs/*)
    [ "${STUB_FAIL_RUN:-0}" = 1 ] && { echo "stub gh: run API error" >&2; exit 1; }
    run_id=${url##*/}; var=STUB_RUN_$run_id
    printf '%s' "${!var:-${STUB_RUN_JSON:-$default_run}}" ;;
  *compare/*)
    [ "${STUB_FAIL_COMPARE:-0}" = 1 ] && { echo "stub gh: compare API error" >&2; exit 1; }
    printf '%s' "${STUB_COMPARE:-$default_compare}" ;;
  *) echo "stub gh: unexpected call $url" >&2; exit 1 ;;
esac
STUB
chmod +x "$WF_SCRIPTS/bin/gh"
make_zip_archive() {
  local source=$1 archive=$2 member=${3:-$(basename "$1")}
  python3 - "$source" "$archive" "$member" <<'PY'
import sys
import zipfile

source, archive, member = sys.argv[1:]
with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
    output.write(source, arcname=member)
PY
}
zip_marker() {
  printf 'source_commit=%s\n' "$1" >"$WF_SCRIPTS/source_commit.txt"
  make_zip_archive "$WF_SCRIPTS/source_commit.txt" "$WF_SCRIPTS/$2.zip" source_commit.txt
}
zip_marker "$(printf '%040d' 1)" marker
zip_marker "$(printf '%040d' 2)" spoof
scope_run() {
  local tested=$1; shift
  local out rc=0
  out=$(env PATH="$WF_SCRIPTS/bin:$PATH" EVENT_NAME=workflow_run REPO=o/r TESTED_SHA="$tested" GH_TOKEN=x GITHUB_OUTPUT=/dev/stdout \
    STUB_ZIP="$WF_SCRIPTS/marker.zip" "$@" bash "$WF_SCRIPTS/cd-e2e-live-scope.sh" 2>&1) || rc=$?
  if [ "$rc" -ne 0 ]; then printf 'exit=%s\n%s\n' "$rc" "$out"; else printf '%s\n' "$out"; fi
}
expect() { local label=$1 o=$2 w; shift 2; o=${o//$'\n'/ }; for w in "$@"; do case " $o " in *" $w "*) ;; *) echo "FAIL $label: expected $w in: $o" >&2; exit 1 ;; esac; done; echo "ok  $label: $o"; }
C1=$(printf '%040d' 1); C2=$(printf '%040d' 2)
expect "live: dispatch" "$(env PATH="$WF_SCRIPTS/bin:$PATH" EVENT_NAME=workflow_dispatch REPO=o/r TESTED_SHA="$C1" GITHUB_OUTPUT=/dev/stdout bash "$WF_SCRIPTS/cd-e2e-live-scope.sh")" ship=true
expect "live: docs/web only" "$(scope_run "$C2" env STUB_RUNS='{"workflow_runs":[{"conclusion":"success"}]}' STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/readme.md"}]}' )" ship=false
for root in server cli dist tests/e2e tests/phase0; do
  expect "live: shipped root $root" "$(scope_run "$C2" env STUB_RUNS='{"workflow_runs":[{"conclusion":"success"}]}' STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE="{\"status\":\"ahead\",\"behind_by\":0,\"ahead_by\":1,\"commits\":[{}],\"files\":[{\"filename\":\"$root/file\"}]}" )" ship=true
done
expect "live: workflow rename out of shipped path" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/new","previous_filename":"server/old"}]}' )" ship=true
expect "live: latest real run failed" "$(scope_run "$C2" env STUB_RUNS='{"workflow_runs":[{"conclusion":"cancelled"},{"conclusion":"failure"}]}' STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' )" ship=true "concluded failure;"
expect "live: skipped then failure retries" "$(scope_run "$C2" env STUB_RUNS='{"workflow_runs":[{"conclusion":"skipped"},{"conclusion":"failure"}]}' STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' )" ship=true "concluded failure;"
expect "live: skipped/cancelled ignored" "$(scope_run "$C2" env STUB_RUNS='{"workflow_runs":[{"conclusion":"skipped"},{"conclusion":"cancelled"}]}' STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/readme.md"}]}' )" ship=false
expect "live: same commit" "$(scope_run "$C1" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' )" ship=false
for provenance in workflow fork failed; do
  case $provenance in
    workflow) run='{"path":".github/workflows/ci.yml","event":"workflow_run","head_branch":"main","conclusion":"success","repository":{"full_name":"o/r"},"head_repository":{"full_name":"o/r"}}' ;;
    fork) run='{"path":".github/workflows/cd-e2e-live.yml","event":"workflow_run","head_branch":"main","conclusion":"success","repository":{"full_name":"o/r"},"head_repository":{"full_name":"evil/fork"}}' ;;
    failed) run='{"path":".github/workflows/cd-e2e-live.yml","event":"workflow_run","head_branch":"main","conclusion":"failure","repository":{"full_name":"o/r"},"head_repository":{"full_name":"o/r"}}' ;;
  esac
  expect "live: $provenance marker provenance rejected" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_RUN_2="$run" )" ship=true "verified e2e-live-passed"
done
for api_case in runs artifacts compare; do
  case $api_case in
    runs) extra='STUB_FAIL_RUNS=1' ;;
    artifacts) extra='STUB_FAIL_ARTIFACTS=1' ;;
    compare) extra='STUB_FAIL_COMPARE=1' ;;
  esac
  if [ "$api_case" = compare ]; then
    expect "live: $api_case API error fails closed" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' "$extra")" ship=true "compare"
  else
    expect "live: $api_case API error fails closed" "$(scope_run "$C2" env "$extra")" ship=true "list"
  fi
done
# An untrusted newest marker is skipped and the older valid marker is used.
expect "live: spoofed newest marker uses older valid marker" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":2,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"created_at":"2026-12-14","workflow_run":{"id":3}},{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"created_at":"2026-12-13","workflow_run":{"id":2}}]}' STUB_RUN_3='{"path":".github/workflows/ci.yml","event":"workflow_run","head_branch":"main","conclusion":"success","repository":{"full_name":"o/r"},"head_repository":{"full_name":"o/r"}}' STUB_RUN_2='{"path":".github/workflows/cd-e2e-live.yml","event":"workflow_run","head_branch":"main","conclusion":"success","repository":{"full_name":"o/r"},"head_repository":{"full_name":"o/r"}}' STUB_ZIP_2="$WF_SCRIPTS/marker.zip" STUB_ZIP_3="$WF_SCRIPTS/spoof.zip" STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"server/src/main.rs"}]}' )" ship=true
for bad in no-marker expired malformed wrong-name; do
  zip="$WF_SCRIPTS/marker.zip"
  case $bad in
    no-marker) arts='{"artifacts":[]}' ;;
    expired) arts='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":true,"size_in_bytes":100,"workflow_run":{"id":2}}]}' ;;
    malformed) zip_marker bad malformed; zip="$WF_SCRIPTS/malformed.zip"; arts='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' ;;
    wrong-name) printf 'source_commit=%s\n' "$C1" >"$WF_SCRIPTS/wrong.txt"; make_zip_archive "$WF_SCRIPTS/wrong.txt" "$WF_SCRIPTS/wrong.zip" wrong.txt; zip="$WF_SCRIPTS/wrong.zip"; arts='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' ;;
  esac
  result=$(env PATH="$WF_SCRIPTS/bin:$PATH" EVENT_NAME=workflow_run REPO=o/r TESTED_SHA="$C2" GH_TOKEN=x GITHUB_OUTPUT=/dev/stdout STUB_ARTIFACTS="$arts" STUB_ZIP="$zip" bash "$WF_SCRIPTS/cd-e2e-live-scope.sh" 2>&1 || true)
  expect "live: $bad marker fails closed" "$result" ship=true "verified e2e-live-passed"
done
expect "live: provenance/API error" "$(scope_run "$C2" env STUB_FAIL=1)" ship=true "list"
expect "live: diverged/truncated comparison" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"behind","behind_by":1,"ahead_by":1,"commits":[],"files":[]}' )" ship=true "non-linear or truncated"
expect "live: empty files with ahead_by" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[]}' )" ship=true "non-linear or truncated"
expect "live: null files fails closed" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":null}' )" ship=true "non-linear or truncated"
expect "live: 300 files fails closed" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE="$(python3 -c 'import json; print(json.dumps({"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/a"}]*300}))')" )" ship=true "non-linear or truncated"
expect "live: ahead_by mismatch fails closed" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"ahead","behind_by":0,"ahead_by":2,"commits":[{}],"files":[{"filename":"docs/a"}]}' )" ship=true "non-linear or truncated"
expect "live: diverged status fails closed" "$(scope_run "$C2" env STUB_ARTIFACTS='{"artifacts":[{"id":1,"name":"e2e-live-passed","expired":false,"size_in_bytes":100,"workflow_run":{"id":2}}]}' STUB_COMPARE='{"status":"diverged","behind_by":1,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/a"}]}' )" ship=true "non-linear or truncated"

echo "=== 2b2. SaaS gate scope (extracted script, stubbed gh) ==="
saas_dep="1111111111111111111111111111111111111111"
saas_head="2222222222222222222222222222222222222222"
saas_alt_sha="3333333333333333333333333333333333333333"
mkdir -p "$WF_SCRIPTS/saas-bin" "$WF_SCRIPTS/saas-zips"
python3 - "$WF_SCRIPTS/saas-zips" "$saas_dep" <<'PY'
import pathlib, sys, zipfile

zdir = pathlib.Path(sys.argv[1])
dep = sys.argv[2]
for name, filename, body in (
    ("dep.zip", "deployed-saas.txt", f"source_commit={dep}\n"),
    ("bad.zip", "deployed-saas.txt", "source_commit=notasha\n"),
    ("wrongfile.zip", "other.txt", f"source_commit={dep}\n"),
):
    with zipfile.ZipFile(zdir / name, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(filename, body)
PY

cat >"$WF_SCRIPTS/saas-bin/gh" <<'SAAS_STUB'
#!/usr/bin/env bash
set -euo pipefail
[ "${STUB_FAIL:-0}" = 1 ] && { echo "stub gh: API error" >&2; exit 1; }
url="${2:-}"
default_empty='{"artifacts":[]}'
case "$url" in
  *"actions/artifacts?name=deployed-saas-production"*)
    printf '%s\n' "${STUB_ARTIFACTS_PROD:-$default_empty}"
    ;;
  *"actions/artifacts?name=deployed-saas-staging"*)
    printf '%s\n' "${STUB_ARTIFACTS_STAGING:-$default_empty}"
    ;;
  *"actions/runs/101")
    printf '%s\n' "${STUB_RUN_101:?}"
    ;;
  *"actions/runs/102")
    printf '%s\n' "${STUB_RUN_102:?}"
    ;;
  *"actions/artifacts/501/zip")
    cat "${STUB_ZIP_501:?}"
    ;;
  *"actions/artifacts/502/zip")
    cat "${STUB_ZIP_502:?}"
    ;;
  *compare/*)
    [ "${STUB_FAIL_COMPARE:-0}" = 1 ] && { echo "stub gh: compare error" >&2; exit 1; }
    if [ -n "${STUB_EXPECT_COMPARE:-}" ] && [ "$url" != "$STUB_EXPECT_COMPARE" ]; then
      echo "stub gh: unexpected compare URL $url (expected $STUB_EXPECT_COMPARE)" >&2
      exit 1
    fi
    printf '%s\n' "${STUB_COMPARE:?}"
    ;;
  *)
    echo "stub gh: unexpected call $*" >&2
    exit 1
    ;;
esac
SAAS_STUB
chmod +x "$WF_SCRIPTS/saas-bin/gh"

saas_art_501='{"artifacts":[{"id":501,"name":"deployed-saas-production","expired":false,"size_in_bytes":180,"created_at":"2026-12-13T10:00:00Z","workflow_run":{"id":101,"head_branch":"main","repository_id":1,"head_repository_id":1}}]}'
saas_art_stg_501='{"artifacts":[{"id":501,"name":"deployed-saas-staging","expired":false,"size_in_bytes":180,"created_at":"2026-12-13T10:00:00Z","workflow_run":{"id":101,"head_branch":"main","repository_id":1,"head_repository_id":1}}]}'
saas_art_502_501='{"artifacts":[{"id":502,"name":"deployed-saas-production","expired":false,"size_in_bytes":180,"created_at":"2026-12-13T11:00:00Z","workflow_run":{"id":102,"head_branch":"main","repository_id":1,"head_repository_id":1}},{"id":501,"name":"deployed-saas-production","expired":false,"size_in_bytes":180,"created_at":"2026-12-13T10:00:00Z","workflow_run":{"id":101,"head_branch":"main","repository_id":1,"head_repository_id":1}}]}'
saas_art_502_only='{"artifacts":[{"id":502,"name":"deployed-saas-production","expired":false,"size_in_bytes":180,"created_at":"2026-12-13T11:00:00Z","workflow_run":{"id":102,"head_branch":"main","repository_id":1,"head_repository_id":1}}]}'

saas_run_valid='{"id":101,"path":".github/workflows/cd-saas.yml","event":"workflow_run","head_branch":"main","conclusion":"success","head_sha":"'"$saas_dep"'","repository":{"id":1},"head_repository":{"id":1}}'
saas_run_moved_head='{"id":101,"path":".github/workflows/cd-saas.yml","event":"workflow_run","head_branch":"main","conclusion":"success","head_sha":"'"$saas_head"'","repository":{"id":1},"head_repository":{"id":1}}'
saas_run_spoof_wf='{"id":102,"path":".github/workflows/ci.yml","event":"workflow_run","head_branch":"main","conclusion":"success","head_sha":"'"$saas_alt_sha"'","repository":{"id":1},"head_repository":{"id":1}}'
saas_run_failed='{"id":102,"path":".github/workflows/cd-saas.yml","event":"workflow_run","head_branch":"main","conclusion":"failure","head_sha":"'"$saas_alt_sha"'","repository":{"id":1},"head_repository":{"id":1}}'
saas_run_dispatch='{"id":102,"path":".github/workflows/cd-saas.yml","event":"workflow_dispatch","head_branch":"main","conclusion":"success","head_sha":"'"$saas_alt_sha"'","repository":{"id":1},"head_repository":{"id":1}}'

saas_dep_zip="$WF_SCRIPTS/saas-zips/dep.zip"
saas_bad_zip="$WF_SCRIPTS/saas-zips/bad.zip"
saas_wrongfile_zip="$WF_SCRIPTS/saas-zips/wrongfile.zip"

saas_gate() {
  local o
  o=$(env PATH="$WF_SCRIPTS/saas-bin:$PATH" ENABLED=true EVENT_NAME=workflow_run \
    SHA="${SAAS_TEST_SHA:-$saas_head}" GH_TOKEN=x REPO=o/r \
    PROD_INFRA_ENABLED="${SAAS_TEST_PROD:-true}" GITHUB_OUTPUT=/dev/stdout \
    STUB_ZIP_501="${STUB_ZIP_501:-$saas_dep_zip}" \
    bash "$WF_SCRIPTS/cd-saas-gate.sh" 2>&1)
  printf '%s\n' "$o" | grep -E '^changed=' | tail -n 1
}

cmp_docs='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/ci.md"},{"filename":"openspec/specs/x.md"},{"filename":".agents/skills/s/SKILL.md"}]}'
expect "cd-saas: docs/openspec generated files only" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_docs" saas_gate)" changed=false

cmp_runtime='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/ci.md"},{"filename":"web/app/page.tsx"}]}'
expect "cd-saas: runtime path changed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_runtime" saas_gate)" changed=true

cmp_unknown='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"new-service/main.rs"}]}'
expect "cd-saas: unknown path fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_unknown" saas_gate)" changed=true

cmp_rename='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/moved.md","previous_filename":"server/src/main.rs"}]}'
expect "cd-saas: rename from runtime fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_rename" saas_gate)" changed=true

expect "cd-saas: marker source_commit beats run head_sha when main moved" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_moved_head" STUB_EXPECT_COMPARE="repos/o/r/compare/$saas_dep...$saas_head" STUB_COMPARE="$cmp_runtime" saas_gate)" changed=true

expect "cd-saas: spoofed workflow artifact skipped in favor of valid marker" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_502_501" STUB_RUN_102="$saas_run_spoof_wf" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_docs" saas_gate)" changed=false

expect "cd-saas: only spoofed workflow artifact fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_502_only" STUB_RUN_102="$saas_run_spoof_wf" saas_gate)" changed=true

expect "cd-saas: failed cd-saas run marker fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_502_only" STUB_RUN_102="$saas_run_failed" saas_gate)" changed=true

expect "cd-saas: manual workflow_dispatch run marker fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_502_only" STUB_RUN_102="$saas_run_dispatch" saas_gate)" changed=true

expect "cd-saas: no marker yet fails closed" \
  "$(saas_gate)" changed=true

expect "cd-saas: malformed marker zip fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_ZIP_501="$saas_bad_zip" saas_gate)" changed=true

expect "cd-saas: wrong filename in marker zip fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_ZIP_501="$saas_wrongfile_zip" saas_gate)" changed=true

cmp_300=$(python3 -c 'import json; print(json.dumps({"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/a.md"}]*300}))')
expect "cd-saas: truncated compare fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_300" saas_gate)" changed=true

cmp_null_files='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":null}'
expect "cd-saas: missing files list (null) fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_null_files" saas_gate)" changed=true

cmp_empty_files='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[]}'
expect "cd-saas: empty files list with ahead_by=1 fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_empty_files" saas_gate)" changed=true

cmp_ahead_mismatch='{"status":"ahead","behind_by":0,"ahead_by":2,"commits":[{}],"files":[{"filename":"docs/ci.md"}]}'
expect "cd-saas: ahead_by mismatch fails closed" \
  "$(STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_ahead_mismatch" saas_gate)" changed=true

expect "cd-saas: api error fails closed" \
  "$(STUB_FAIL=1 saas_gate)" changed=true

expect "cd-saas: head equals deployed SHA" \
  "$(SAAS_TEST_SHA="$saas_dep" STUB_ARTIFACTS_PROD="$saas_art_501" STUB_RUN_101="$saas_run_valid" saas_gate)" changed=false

expect "cd-saas: staging-only marker skips docs" \
  "$(SAAS_TEST_PROD=false STUB_ARTIFACTS_STAGING="$saas_art_stg_501" STUB_RUN_101="$saas_run_valid" STUB_COMPARE="$cmp_docs" saas_gate)" changed=false

echo "=== 2b3. Promoted PR cache content validation ==="
python3 - "$WF_SCRIPTS/promote-repo" <<'PY'
import io
import json
import os
import pathlib
import shutil
import subprocess
import tarfile

root = pathlib.Path(os.sys.argv[1])
shutil.rmtree(root, ignore_errors=True)
(root / "tests" / "ci").mkdir(parents=True)
(root / ".ci-out").mkdir()
(root / ".turbo" / "cache").mkdir(parents=True)
shutil.copy2("turbo.json", root / "turbo.json")
shutil.copy2("tests/ci/tasks.sh", root / "tests" / "ci" / "tasks.sh")
shutil.copy2("tests/ci/plan-check.sh", root / "tests" / "ci" / "plan-check.sh")

h_web = "aaaa1111aaaa1111"
h_keep = "bbbb2222bbbb2222"
h_sbom = "cccc3333cccc3333"
(root / ".ci-out" / "plan.json").write_text(json.dumps({
    "tasks": [
        {"taskId": "//#web", "hash": h_web, "cache": {"status": "HIT"}},
        {"taskId": "//#idp", "hash": h_keep, "cache": {"status": "HIT"}},
        {"taskId": "//#sbom", "hash": h_sbom, "cache": {"status": "HIT"}},
    ]
}), encoding="utf-8")
(root / ".ci-out" / "imported-hashes").write_text(f"{h_web}\n{h_keep}\n{h_sbom}\n", encoding="utf-8")

def write_entry(directory: pathlib.Path, h: str, tar_members: list[tuple[str, bytes, int]], manifest_files: dict | None = None, meta_hash: str | None = None):
    if manifest_files is None:
        manifest_files = {p: {"size": len(b), "mtime_nanos": 1, "mode": 420, "is_dir": False} for p, b, t in tar_members if t == tarfile.REGTYPE}
    (directory / f"{h}-meta.json").write_text(json.dumps({"hash": meta_hash or h, "duration": 10}), encoding="utf-8")
    (directory / f"{h}-manifest.json").write_text(json.dumps({"version": 1, "files": manifest_files, "order": list(manifest_files.keys())}), encoding="utf-8")
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as tf:
        for name, data, kind in tar_members:
            ti = tarfile.TarInfo(name=name)
            ti.type = kind
            if kind == tarfile.SYMTYPE:
                ti.linkname = "/etc/passwd"
            else:
                ti.size = len(data)
            tf.addfile(ti, io.BytesIO(data) if kind == tarfile.REGTYPE else None)
    zst = subprocess.check_output(["zstd", "-q", "-c"], input=buf.getvalue())
    (directory / f"{h}.tar.zst").write_bytes(zst)

# 1. Valid log-only entry for outputs:[] HIT task (including ./-prefixed and 00000000000/-prefixed tar members) -> staged and promoted; no-clobber preserves pre-existing h_keep.
write_entry(
    root / ".turbo" / "cache",
    h_web,
    [("./.turbo/turbo-web.log", b"ok\n", tarfile.REGTYPE)],
    manifest_files={".turbo/turbo-web.log": {"size": 3, "mtime_nanos": 1, "mode": 420, "is_dir": False}},
)
write_entry(
    root / ".turbo" / "cache",
    h_keep,
    [("00000000000/.turbo/turbo-idp.log", b"new-pr-idp\n", tarfile.REGTYPE)],
    manifest_files={".turbo/turbo-idp.log": {"size": 11, "mtime_nanos": 1, "mode": 420, "is_dir": False}},
)
write_entry(root / ".turbo" / "cache", h_sbom, [(".turbo/turbo-sbom.log", b"sbom\n", tarfile.REGTYPE)])
res = subprocess.run(["bash", "tests/ci/plan-check.sh", "stage-promoted", ".ci-out/staged"], cwd=root, check=True, text=True, capture_output=True)
assert res.stdout.strip() == "copied=2", res.stdout
assert not (root / ".ci-out" / "staged" / f"{h_sbom}-meta.json").exists(), "sbom must never be staged"

# Promote into a fresh cache containing an existing h_keep entry that must not be clobbered.
shutil.rmtree(root / ".turbo" / "cache")
(root / ".turbo" / "cache").mkdir(parents=True)
(root / ".turbo" / "cache" / f"{h_keep}-meta.json").write_text("existing-main", encoding="utf-8")
subprocess.run(["bash", "tests/ci/plan-check.sh", "promote", ".ci-out/staged"], cwd=root, check=True)
for sfx in ("-meta.json", "-manifest.json", ".tar.zst"):
    assert (root / ".turbo" / "cache" / f"{h_web}{sfx}").is_file()
assert (root / ".turbo" / "cache" / f"{h_keep}-meta.json").read_text(encoding="utf-8") == "existing-main"
print("ok  promoted-cache: ./ and 00000000000/ tar entries promoted, sbom excluded, no-clobber respected")

# stage-promoted gracefully skips malformed entries with copied=0 instead of failing plan.
shutil.rmtree(root / ".turbo" / "cache")
(root / ".turbo" / "cache").mkdir(parents=True)
write_entry(root / ".turbo" / "cache", h_web, [("server/evil.rs", b"bad", tarfile.REGTYPE)], {".turbo/turbo-web.log": {"is_dir": False}})
stage_skip = root / ".ci-out" / "staged-skip"
shutil.rmtree(stage_skip, ignore_errors=True)
res_skip = subprocess.run(["bash", "tests/ci/plan-check.sh", "stage-promoted", str(stage_skip)], cwd=root, check=True, text=True, capture_output=True)
assert res_skip.stdout.strip() == "copied=0", res_skip.stdout
print("ok  promoted-cache: stage-promoted skips malformed entry gracefully")

def expect_promote_fail(label: str, prep):
    shutil.rmtree(root / ".turbo" / "cache")
    (root / ".turbo" / "cache").mkdir(parents=True)
    src = root / ".ci-out" / "bad"
    shutil.rmtree(src, ignore_errors=True)
    src.mkdir(parents=True)
    prep(src)
    p = subprocess.run(["bash", "tests/ci/plan-check.sh", "promote", str(src)], cwd=root, text=True, capture_output=True)
    assert p.returncode != 0, f"{label}: unexpectedly succeeded"
    assert not any((root / ".turbo" / "cache").iterdir()), f"{label}: partial files copied on failure"
    print(f"ok  promoted-cache: {label} rejected")

expect_promote_fail("workspace file in tar.zst", lambda s: write_entry(s, h_web, [("server/evil.rs", b"bad", tarfile.REGTYPE)], {".turbo/turbo-web.log": {"is_dir": False}}))
expect_promote_fail("symlink in tar.zst", lambda s: write_entry(s, h_web, [(".turbo/turbo-web.log", b"", tarfile.SYMTYPE)], {".turbo/turbo-web.log": {"is_dir": False}}))
expect_promote_fail("non-log path in manifest", lambda s: write_entry(s, h_web, [(".turbo/turbo-web.log", b"ok", tarfile.REGTYPE)], {"server/evil.rs": {"is_dir": False}}))
expect_promote_fail("wrong hash in meta.json", lambda s: write_entry(s, h_web, [(".turbo/turbo-web.log", b"ok", tarfile.REGTYPE)], meta_hash="deadbeefdeadbeef"))
expect_promote_fail("stray filename", lambda s: (write_entry(s, h_web, [(".turbo/turbo-web.log", b"ok", tarfile.REGTYPE)]), (s / "evil.sh").write_text("rm -rf /")))
expect_promote_fail("injected sbom entry", lambda s: write_entry(s, h_sbom, [(".turbo/turbo-sbom.log", b"sbom", tarfile.REGTYPE)]))
PY

echo "=== 2b4. Kani lock, quiet machine and proof schedule (extracted script, stubbed cargo) ==="
bash tests/ci/test-formal-kani.sh "$WF_SCRIPTS/formal-kani-verify.sh"

rm -rf "$WF_SCRIPTS"
trap - EXIT

echo "=== 2c. AI reviewer unit tests (scripts/ai-review) ==="
python3 -m unittest discover -s scripts/ai-review/tests

echo "=== 2e. Load campaign tooling tests (tests/facet-engine, tests/e2e/load) ==="
python3 -m unittest discover -s tests/facet-engine
bash tests/e2e/load/test_cases.sh
fi

IMG="${VERIFY_DOCKER_IMAGE:-}"
if [ -n "$IMG" ]; then
  echo "=== 3. Container smoke tests ($IMG) ==="
  cleanup() {
    docker rm -f smoke-dev smoke-oidc >/dev/null 2>&1 || true
  }
  trap cleanup EXIT

  # Without repo: clear rejection.
  if out=$(docker run --rm -e IDENTITY_PROVIDER=dev "$IMG" 2>&1); then
    echo "::error::image started without GITACL_REPO"; exit 1
  fi
  printf '%s\n' "$out" | grep -Eq 'GITACL_REPO.*(is required|est obligatoire)' || { echo "$out"; exit 1; }

  wait_http() {
    local url="$1" code=000
    for _ in $(seq 1 30); do
      code=$(curl -s -o /dev/null -w '%{http_code}' "$url" || true)
      [ "$code" != 000 ] && { echo "$code"; return 0; }
      sleep 1
    done
    echo "$code"
  }

  # Dev mode + GITHUB_REPO URL without .git: /healthz=200, /ready=503 (upstream intentionally down).
  docker run -d --name smoke-dev -p 127.0.0.1:19090:19090 \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITHUB_REPO=https://github.com/test/repo -e PORT=19090 \
    -e GITACL_UPSTREAM_URL=http://127.0.0.1:1 "$IMG" >/dev/null
  hz=$(wait_http http://127.0.0.1:19090/healthz)
  rd=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19090/ready || true)
  [ "$hz" = 200 ] || { docker logs smoke-dev; echo "smoke-dev /healthz=$hz"; exit 1; }
  [ "$rd" = 503 ] || { docker logs smoke-dev; echo "smoke-dev /ready=$rd"; exit 1; }
  docker rm -f smoke-dev >/dev/null

  # Hosted OIDC profile (OIDC_ORG_ID, without ORG_DOMAIN or OIDC_AUDIENCES): /healthz=200, /ready=503,
  # discovery 200.
  docker run -d --name smoke-oidc -p 127.0.0.1:19091:19091 \
    -e IDENTITY_PROVIDER=oidc \
    -e OIDC_ISSUER=https://issuer.example.test \
    -e OIDC_CLI_CLIENT_ID=cli-test \
    -e OIDC_ORG_ID=org_test \
    -e GITHUB_REPO=https://github.com/test/repo \
    -e PUBLIC_URL=https://gw.example.test \
    -e PORT=19091 \
    -e GITACL_UPSTREAM_URL=http://127.0.0.1:1 "$IMG" >/dev/null
  hz=$(wait_http http://127.0.0.1:19091/healthz)
  rd=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19091/ready || true)
  wk=$(curl -fsS http://127.0.0.1:19091/.well-known/oauth-protected-resource)
  if [ "$hz" != 200 ] || [ "$rd" != 503 ] || ! printf '%s' "$wk" | python3 -c "import json,sys; d=json.load(sys.stdin); assert d['authorization_servers']==['https://issuer.example.test']; assert d['gitfacet_cli_client_id']=='cli-test'; assert d['resource']=='https://gw.example.test'"; then
    docker logs smoke-oidc
    echo "smoke-oidc failed: hz=$hz rd=$rd wk=$wk"
    exit 1
  fi
  docker rm -f smoke-oidc >/dev/null
  echo "Container smoke tests OK (no-repo, dev URL repo, hosted OIDC profile)"
fi
