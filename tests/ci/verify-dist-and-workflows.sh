#!/usr/bin/env bash
# CI/CD & dist/ packaging regression checks:
# 1. Shell syntax + shellcheck on dist/entrypoint.sh and dist/assemble.sh; every pin of
#    dist/versions.env is the default ARG of dist/Dockerfile and dist/Dockerfile.saas.
# 2. GitHub Actions workflow YAML invariants (docs/security/remediation-plan.md, A4 and § 9):
#    - every `uses:` is pinned to a 40-character commit SHA
#    - no `npm install -g` without an exact version
#    - every download-artifact with run-id requires permissions.actions == read
#    - cd-dist: read-only workflow, read-only package job (persist-credentials: false), publish job
#      alone has write permission and executes no repo script, include-hidden-files: true
#    - cd-dist and cd-demo: triggered via workflow_run only after a push to main on this repo;
#      cd-demo build job in production environment, checksums verified (sha256sum -c)
#    - no Docker build pushes to a public registry (push: true forbidden)
#    - ci.yml: plan, conditional shards, isolated ai-review, and final `ci` job on runners from the GITFACET_CI_RUNNER variable with
#      rust-toolchain, running every task of tests/ci/tasks.sh through Turborepo; the tasks hold the
#      security gates (cargo audit/deny, npm audit, trivy, actionlint, zizmor), test suites on the
#      image built once, SBOM and public export; no continue-on-error
#    - AI reviewer is isolated in its own job, stages trusted snapshots, and publishes in that job; the
#      OpenRouter key appears in the start step only, never at job or workflow level
#    - endurance suite in cd-e2e-live on the release image, before the live suite (gates deploys)
#    - deploy chain skipped only through an explicit `scope` decision: cd-dist publishes only a
#      new release, cd-e2e-live/cd-demo/cd-public-pr run their work only when one exists
#    - behaviour of the cd-dist release scope, on a scratch repository with a stubbed gh: an
#      undeployed release is rebuilt, and a commit older than the release is refused (which ci.yml
#      tasks a change re-runs is checked by tests/ci/verify-task-graph.sh)
#    - AI reviewer unit tests (scripts/ai-review/tests, standard library only)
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
fi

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
    try:
        import yaml  # type: ignore
        with open(path, encoding="utf-8") as f:
            return yaml.safe_load(f)
    except ImportError:
        out = subprocess.check_output(
            ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path],
            text=True,
        )
        return json.loads(out)

workflows = {pathlib.Path(p).name: parse_yaml(p) for p in sorted(glob.glob(".github/workflows/*.yml"))}
assert {"ci.yml", "cd-dist.yml", "cd-demo.yml"}.issubset(workflows.keys()), workflows.keys()

# Legacy hosted-identity secrets must never return to any workflow.
for workflow_path in glob.glob(".github/workflows/*.yml"):
    workflow_text = pathlib.Path(workflow_path).read_text(encoding="utf-8")
    assert "CLERK_SECRET_KEY" not in workflow_text, f"{workflow_path}: legacy secret reference"
    assert "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY" not in workflow_text, f"{workflow_path}: legacy public key reference"

import re

# A workflow started by workflow_run after another workflow_run-started one (cd-e2e-live, cd-demo,
# cd-public-pr) only gets read access to the Actions cache: `cache-to` fails its build.
wr = {wf.get("name"): ((wf.get("on", wf.get(True)) or {}).get("workflow_run") or {}).get("workflows") or [] for wf in workflows.values()}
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

GUARDS = (
    "github.event.workflow_run.event == 'push'",
    "github.event.workflow_run.head_branch == 'main'",
    "github.event.workflow_run.head_repository.full_name == github.repository",
)
def guarded(wf_name, job_id, job):
    cond = " ".join(str(job.get("if") or "").split())
    for g in GUARDS:
        assert g in cond, f"{wf_name}:{job_id}: missing guard '{g}'"

# cd-dist: read-only by default, write permission reserved for publish job which executes no script.
cd_dist = workflows["cd-dist.yml"]
assert (cd_dist.get("permissions") or {}).get("contents") == "read", "cd-dist: read-only workflow"
package, publish = cd_dist["jobs"]["package"], cd_dist["jobs"]["publish"]
assert (package.get("permissions") or {}).get("contents") == "read", "cd-dist:package read-only"
assert (publish.get("permissions") or {}).get("contents") == "write", "cd-dist:publish write"
assert publish.get("needs") in ("package", ["package"]), "cd-dist:publish depends on package"
for job_id, job in (("package", package), ("publish", publish)):
    guarded("cd-dist.yml", job_id, job)
for step in package["steps"]:
    if str(step.get("uses") or "").startswith("actions/checkout"):
        assert (step.get("with") or {}).get("persist-credentials") is False, "cd-dist:package persist-credentials"
for step in publish["steps"]:
    run = str(step.get("run") or "")
    assert not re.search(r"(^|[\s;&|(])(\./|bash\s|sh\s|source\s|\.\s)", run), (
        f"cd-dist:publish executes a script: {run[:80]}"
    )
    assert not str(step.get("uses") or "").startswith("./"), "cd-dist:publish: local action"
assert any("sha256sum" in str(s.get("run") or "") and "-c" in str(s.get("run") or "") for s in publish["steps"])
pkg_text = " ".join(str(s.get("run") or "") for s in package["steps"])
assert "DIST_SHA256SUMS" in pkg_text, "cd-dist:package must produce DIST_SHA256SUMS"
up_steps = [s for s in package["steps"] if str(s.get("uses") or "").startswith("actions/upload-artifact")]
assert up_steps and (up_steps[0].get("with") or {}).get("include-hidden-files") is True
assert any((s.get("with") or {}).get("name") == "release-image" for s in up_steps), "cd-dist: verified release image artifact"
assert "git-acl-release.tar.gz.sha256" in pkg_text and "sha256sum git-acl-release.tar.gz" in pkg_text, "cd-dist: release image checksum"
assert "IMAGE_SHA256" not in pkg_text, "cd-dist: no redundant image checksum sidecar"
cd_dist_build = [s for s in package["steps"] if str(s.get("uses") or "").startswith("docker/build-push-action")]
assert cd_dist_build and "org.opencontainers.image.source=https://github.com/${{ github.repository }}" in str(cd_dist_build[0].get("with") or {}), "cd-dist: OCI source label"
heavy_runner = "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}"
cd_amd64_runner = "${{ vars.GITFACET_CD_AMD64_RUNNER || 'ubuntu-latest' }}"
assert package.get("runs-on") == cd_amd64_runner, "cd-dist:package amd64 release runner"
assert int(package.get("timeout-minutes") or 0) >= 35, "cd-dist:package cold amd64 timeout headroom"

# cd-demo: chained after cd-e2e-live, same branch/repo guards; build (production environment)
# verifies checksums without re-assembly and builds the image, deploy applies it with OpenTofu.
cd_demo_wf = workflows["cd-demo.yml"]
wr_on = cd_demo_wf.get("on", cd_demo_wf.get(True, {})).get("workflow_run") or {}
assert wr_on.get("workflows") == ["cd-e2e-live"], f"cd-demo must follow cd-e2e-live: {wr_on}"
build = cd_demo_wf["jobs"]["build"]
deploy = cd_demo_wf["jobs"]["deploy"]
guarded("cd-demo.yml", "build", build)
guarded("cd-demo.yml", "deploy", deploy)
guarded("cd-e2e-live.yml", "live", workflows["cd-e2e-live.yml"]["jobs"]["live"])
guarded("cd-saas.yml", "gate", workflows["cd-saas.yml"]["jobs"]["gate"])
assert build.get("environment") == "production", "cd-demo:build production environment"
assert build.get("runs-on") == "ubuntu-latest", "cd-demo:build stays on GitHub-hosted production runner"
build_runs = " ".join(str(s.get("run") or "") for s in build["steps"])
assert "sha256sum" in build_runs and "-c DIST_SHA256SUMS" in build_runs, "cd-demo: sha256sum -c"
assert "assemble.sh" not in build_runs, "cd-demo: no re-assembly"
assert any(str(s.get("name") or "") == "Download verified release image from cd-e2e-live" for s in build["steps"]), "cd-demo: image promotion download"
load_image = [s for s in build["steps"] if str(s.get("name") or "").startswith("Verify and load release image")]
assert load_image and all(token in str(load_image[0].get("run") or "") for token in (
    "grep -Eq '^[0-9a-f]{64}  git-acl-release\\.tar\\.gz$'",
    "[ \"$(wc -l <\"$IMAGE_DIR/git-acl-release.tar.gz.sha256\")\" -eq 1 ]",
    "sha256sum --strict --quiet -c git-acl-release.tar.gz.sha256",
)), "cd-demo: strict image checksum verification"
assert "IMAGE_SHA256" not in build_runs, "cd-demo: no redundant image checksum sidecar"
build_action = [s for s in build["steps"] if str(s.get("uses") or "").startswith("docker/build-push-action")]
assert build_action and "workflow_dispatch" in str(build_action[0].get("if") or ""), "cd-demo: chained path must not rebuild"
railway_buildx = [s for s in build["steps"] if str(s.get("uses") or "").startswith("docker/setup-buildx-action")]
assert railway_buildx and "github.event_name == 'workflow_dispatch'" in str(railway_buildx[0].get("if") or ""), "cd-demo: chained path skips buildx setup"
assert "needs.scope.outputs.ship == 'true'" in " ".join(str(deploy.get("if") or "").split()), (
    "cd-demo:deploy must run only for a new release"
)
deploy_runs = " ".join(str(s.get("run") or "") for s in deploy["steps"])

# CD routing keeps CPU-heavy build/test jobs configurable while deployment environments and
# package pushes remain on GitHub-hosted runners.
cd_e2e_live = workflows["cd-e2e-live.yml"]
assert cd_e2e_live["jobs"]["live"].get("runs-on") == cd_amd64_runner, "cd-e2e-live:live amd64 release runner"
cd_saas = workflows["cd-saas.yml"]
assert cd_saas["jobs"]["build"].get("runs-on") == "ubuntu-latest", "cd-saas:build staging/package-write runner"
assert cd_saas["jobs"]["deploy-production"].get("runs-on") == "ubuntu-latest", "cd-saas:deploy-production production runner"
cd_public_pr = workflows["cd-public-pr.yml"]
assert cd_public_pr["jobs"]["prepare"].get("runs-on") == heavy_runner, "cd-public-pr:prepare heavy runner"

# Scanner archives must follow the runner architecture and stay in the per-job temporary directory.
for wf_name, job_id in (("ci.yml", "shard-fast"), ("ci.yml", "shard-dist"), ("ci.yml", "shard-public"), ("cd-public-pr.yml", "prepare")):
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
    if (wf_name, job_id) in (("ci.yml", "shard-fast"), ("ci.yml", "shard-public"), ("cd-public-pr.yml", "prepare")):
        assert "pipx install --force" in scanner_text, f"{wf_name}:{job_id}: zizmor must be force-installed"
    else:
        assert "pipx install" not in scanner_text, f"{wf_name}:{job_id}: unused zizmor install"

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

live_runs = " ".join(str(s.get("run") or "") for s in cd_e2e_live["jobs"]["live"].get("steps") or [])
assert "grep -Eq '^[0-9a-f]{64}  git-acl-release\\.tar\\.gz$'" in live_runs
assert "[ \"$(wc -l <\"$IMAGE_DIR/git-acl-release.tar.gz.sha256\")\" -eq 1 ]" in live_runs
assert "sha256sum --strict --quiet -c git-acl-release.tar.gz.sha256" in live_runs
assert "IMAGE_SHA256" not in live_runs, "cd-e2e-live: no redundant image checksum sidecar"

# ci.yml: plan, conditional shards, isolated reviewer, and final blocking ci job.
ci_wf = workflows["ci.yml"]
ci_jobs = ci_wf["jobs"]
expected = {"plan", "shard-fast", "shard-e2e-host", "build-dist", "shard-dist", "shard-security", "shard-load", "shard-saas", "shard-public", "ai-review", "ci"}
assert expected.issubset(ci_jobs), f"ci.yml: missing jobs {expected - set(ci_jobs)}"
for job_id, job in ci_jobs.items():
    assert job.get("continue-on-error") in (None, False), f"ci.yml:{job_id} continue-on-error"
    if job_id in {"plan", "ai-review", "ci"}:
        assert job.get("runs-on") == "ubuntu-latest", f"ci.yml:{job_id}: light runner"
    elif job_id in {"shard-fast", "shard-e2e-host", "build-dist", "shard-dist", "shard-security", "shard-load", "shard-saas", "shard-public"}:
        assert job.get("runs-on") == "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}", f"ci.yml:{job_id}: heavy runner"
    for step in job.get("steps") or []:
        assert step.get("continue-on-error") in (None, False), f"ci.yml:{job_id}: step continue-on-error"
        if str(step.get("uses") or "").startswith("actions/checkout"):
            assert (step.get("with") or {}).get("persist-credentials") is False, f"ci.yml:{job_id}: checkout credentials"
        assert "${{" not in str(step.get("run") or ""), f"ci.yml:{job_id}: direct interpolation in run"
for job_id in ("shard-fast", "shard-e2e-host", "build-dist", "shard-dist", "shard-security", "shard-load", "shard-saas", "shard-public"):
    assert "needs.plan.outputs" in str(ci_jobs[job_id].get("if") or ""), f"ci.yml:{job_id}: conditional flag"
    assert ci_jobs[job_id].get("timeout-minutes") == (35 if job_id == "shard-e2e-host" else 30)
for job_id in ("shard-dist", "shard-security", "shard-load"):
    condition = " ".join(str(ci_jobs[job_id].get("if") or "").split())
    assert "!cancelled()" in condition, f"ci.yml:{job_id}: missing cancellation guard"
    assert "needs.plan.result == 'success'" in condition, f"ci.yml:{job_id}: plan must succeed"
for job_id in ("shard-dist", "shard-security", "shard-load"):
    shard_text = json.dumps(ci_jobs[job_id])
    assert "sha256sum --strict --quiet -c git-acl-dist.tar.gz.sha256" in shard_text, f"ci.yml:{job_id}: image checksum verification"
assert not any(str(s.get("uses") or "").startswith("docker/setup-buildx-action") for s in ci_jobs["shard-load"].get("steps") or []), "ci.yml:shard-load: no buildx setup"
dist_cache = next(s for s in ci_jobs["shard-dist"].get("steps") or [] if str(s.get("uses") or "").startswith("Swatinem/rust-cache"))
assert "contains(needs.plan.outputs.dist_tasks, 'sbom')" in str(dist_cache.get("if") or ""), "ci.yml:shard-dist: Rust cache only for sbom"
assert ci_jobs["ai-review"].get("timeout-minutes") == 60, "ci.yml:ai-review: timeout headroom for GITFACET_REVIEW_MAX_SECONDS"
assert ci_jobs["ci"].get("name") == "ci" and ci_jobs["ci"].get("if") == "always()"
assert set(ci_jobs["ci"].get("needs") or []) == expected - {"ci"}
assert ci_jobs["ci"].get("permissions") == {"contents": "read"}
plan = ci_jobs["plan"]
plan_runs = " ".join(str(s.get("run") or "") for s in plan.get("steps") or [])
assert plan.get("outputs", {}).get("run_fast") and plan.get("outputs", {}).get("run_build_dist")
assert "tasks.sh install-scripts" in plan_runs and "npm ci --prefer-offline --ignore-scripts" in plan_runs
assert "turbo run" in plan_runs and "--dry=json" in plan_runs
assert "published" in plan_runs and "imported" in plan_runs and "rm -f .turbo/cache" in plan_runs
assert "GITFACET_CI_IMPORT_PR_CACHE" in json.dumps(plan)
import_image = next((s for s in plan.get("steps") or [] if s.get("id") == "import-dist-image"), None)
assert import_image, "ci.yml:plan: image import step"
assert (import_image.get("env") or {}).get("BEFORE") == "${{ github.event.before }}", "ci.yml:plan: image import previous-commit guard input"
import_if = " ".join(str(import_image.get("if") or "").split())
for guard in ("vars.GITFACET_CI_IMPORT_PR_CACHE != 'false'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'strict'", "steps.plan.outputs.full_run != 'true'", "steps.plan.outputs.run_dist == 'true'", "steps.plan.outputs.run_load == 'true'"):
    assert guard in import_if, f"ci.yml:plan: image import missing guard {guard}"
import_run = str(import_image.get("run") or "")
assert "DIST_INPUT_SHA256" in import_run and "sha256sum --strict --quiet -c" in import_run and "assemble.sh" in import_run, "ci.yml:plan: image input checksum validation"
assert 'git cat-file -e "$BEFORE^{commit}"' in import_run, "ci.yml:plan: image import validates previous commit"
assert 'git diff --quiet "$BEFORE" "$SHA" -- .github/workflows/ci.yml turbo.json tests/ci/ dist/assemble.sh' in import_run, "ci.yml:plan: image import workflow-change guard"
assert 'echo "run_build_dist=$run_build_dist" >>"$GITHUB_OUTPUT"' in import_run, "ci.yml:plan: guarded image import preserves build flag"
assert "run_build_dist=$run_build_dist" in import_run, "ci.yml:plan: image import controls build-dist"

# A distributable image is reusable only when assembled inputs and target runner match.
assert (import_image.get("env") or {}).get("TARGET_RUNNER") == heavy_runner, "ci.yml:plan: image import runner input"
assert 'printf '"'"'runner=%s\\n'"'"' "$TARGET_RUNNER"' in import_run, "ci.yml:plan: runner-aware input hash"
build_dist_run = " ".join(str(step.get("run") or "") for step in ci_jobs["build-dist"].get("steps") or [])
build_dist_env = ci_jobs["build-dist"].get("env") or {}
assert build_dist_env.get("TARGET_RUNNER") == heavy_runner, "ci.yml:build-dist: image build runner input"
assert 'printf '"'"'runner=%s\\n'"'"' "$TARGET_RUNNER"' in build_dist_run, "ci.yml:build-dist: runner-aware input hash"
assert 'dist_scope="git-acl-dist${arch_suffix}"' in build_dist_run and "aarch64|arm64" in build_dist_run, "ci.yml:build-dist: arch-scoped BuildKit cache"
tasks_text = pathlib.Path("tests/ci/tasks.sh").read_text(encoding="utf-8")
assert "GITACL_LOAD_PROJECT=gitacl-load-1" in tasks_text and "GITACL_LOAD_PROJECT=gitacl-load-2" in tasks_text, "tasks.sh: load shards need distinct Compose projects"
assert 'LOAD_WORK="$REPO_ROOT/tests/e2e/.work/load-1"' in tasks_text and 'LOAD_WORK="$REPO_ROOT/tests/e2e/.work/load-2"' in tasks_text, "tasks.sh: load shards need distinct work directories"
assert 'export GITACL_CORE_PROJECT="${GITACL_LOAD_PROJECT:-gitacl-load}"' in pathlib.Path("tests/e2e/load/lib.sh").read_text(encoding="utf-8"), "load harness must consume GITACL_LOAD_PROJECT"
assert "docker_arch_suffix()" in tasks_text and 'scoped="${scope}${arch_suffix}"' in tasks_text and 'scope=${extra_scope}${arch_suffix}' in tasks_text, "tasks.sh: arch-scoped BuildKit caches"
cache_scope_env = os.environ.copy()
cache_scope_env.pop("CI_BUILDKIT_CACHE_FROM_SCOPES", None)
cache_scope_test = subprocess.run(["bash", "tests/ci/tasks.sh", "cache-scopes"], env=cache_scope_env, text=True, capture_output=True)
assert cache_scope_test.returncode == 0 and cache_scope_test.stdout == "", "tasks.sh: cache scopes tolerate set -u without environment"
all_tasks = subprocess.check_output(["bash", "tests/ci/tasks.sh", "list"], text=True).split() + ["sbom"]
turbo_tasks = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8"))["tasks"]
scripts = json.loads(pathlib.Path("package.json").read_text(encoding="utf-8"))["scripts"]
assert set(turbo_tasks) == set(all_tasks), "turbo.json task graph mismatch"
for t in all_tasks:
    assert scripts.get(t) == f"bash tests/ci/tasks.sh run {t}", f"package.json script {t}"
    assert re.search(rf"^task_{re.escape(t)}\(\)", tasks_text, re.M), f"task_{t} missing"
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
assert "plan-check.sh check" in json.dumps(ci_jobs["ci"])
assert "plan-check.sh export" in json.dumps(ci_jobs["ci"])
assert "merged.json" in json.dumps(ci_jobs["ci"])
assert "-mtime +14 -delete" in json.dumps(ci_jobs["ci"])
assert "plan-check.sh check forced" in json.dumps(ci_jobs["ci"])
assert "IMPORT_MODE" not in json.dumps(ci_jobs["ci"]) and "gh run download" not in json.dumps(ci_jobs["ci"])
ci_plan_downloads = [
    (job_id, step.get("with") or {})
    for job_id, job in ci_jobs.items()
    for step in (job.get("steps") or [])
    if str(step.get("uses") or "").startswith("actions/download-artifact") and (step.get("with") or {}).get("name") == "ci-plan"
]
assert len(ci_plan_downloads) >= 7, f"ci.yml: expected >= 7 ci-plan downloads, got {len(ci_plan_downloads)}"
for job_id, w in ci_plan_downloads:
    assert w.get("path") == ".ci-out", f"ci.yml:{job_id}: ci-plan must download into .ci-out (LCA stripping), got {w!r}"
for t, cfg in turbo_tasks.items():
    assert not cfg.get("dependsOn"), f"turbo.json:{t}: sharded CI requires independent tasks (no dependsOn)"

def step_indices(job, pred):
    return [i for i, s in enumerate(job.get("steps") or []) if pred(s)]

# plan ordering & strict shard partitioning
p_install = step_indices(plan, lambda s: "tasks.sh install-scripts" in str(s.get("run") or ""))
p_npm = step_indices(plan, lambda s: "npm ci --prefer-offline --ignore-scripts" in str(s.get("run") or ""))
p_restore = step_indices(plan, lambda s: str(s.get("uses") or "").startswith("actions/cache/restore"))
p_import = step_indices(plan, lambda s: s.get("name") == "Import merged pull request cache")
p_dry = step_indices(plan, lambda s: "--dry=json" in str(s.get("run") or ""))
p_upload_plan = step_indices(plan, lambda s: str(s.get("uses") or "").startswith("actions/upload-artifact") and (s.get("with") or {}).get("name") == "ci-plan")
assert p_install and p_npm and p_install[0] < p_npm[0], "ci.yml:plan: install-scripts must precede npm ci"
assert p_restore and p_import and p_dry and p_upload_plan, "ci.yml:plan: missing cache/plan steps"
assert len(p_restore) == 1, f"ci.yml:plan: expected exactly one cache restore, got {len(p_restore)}"
assert (plan["steps"][p_restore[0]].get("id") == "restore-cache"), "ci.yml:plan: restore must expose id restore-cache"
assert p_restore[0] < p_import[0] < p_dry[0], "ci.yml:plan: restore -> import -> dry-run order violated"
plan_import_if = " ".join(str(plan["steps"][p_import[0]].get("if") or "").split())
for guard in ("github.event_name == 'push'", "github.ref == 'refs/heads/main'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'false'"):
    assert guard in plan_import_if, f"ci.yml:plan: import missing guard {guard}"
plan_upload_path = str((plan["steps"][p_upload_plan[0]].get("with") or {}).get("path") or "")
assert ".turbo/cache" not in plan_upload_path and ".ci-out/imported\n" not in (plan_upload_path + "\n") and ".ci-out/imported-hashes" in plan_upload_path, "ci.yml:plan: ci-plan must upload imported-hashes only, never .turbo/cache or .ci-out/imported"
# Promoted PR cache is a separate, short-lived artifact and is enabled only for trusted main pushes.
p_promote_stage = step_indices(plan, lambda s: s.get("id") == "promote-cache")
p_upload_promoted = step_indices(plan, lambda s: str(s.get("uses") or "").startswith("actions/upload-artifact") and (s.get("with") or {}).get("name") == "ci-plan-promoted-cache")
assert p_promote_stage and p_upload_promoted, "ci.yml:plan: missing promoted cache stage/upload"
stage_if = " ".join(str(plan["steps"][p_promote_stage[0]].get("if") or "").split())
upload_promoted = plan["steps"][p_upload_promoted[0]]
upload_if = " ".join(str(upload_promoted.get("if") or "").split())
for cond in ("github.event_name == 'push'", "github.ref == 'refs/heads/main'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'false'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'strict'"):
    assert cond in stage_if and cond in upload_if, f"ci.yml:plan: promoted cache missing guard {cond}"
assert "steps.promote-cache.outputs.has_promoted == 'true'" in upload_if
assert (upload_promoted.get("with") or {}).get("retention-days") == 1
assert (upload_promoted.get("with") or {}).get("include-hidden-files") is True
assert (upload_promoted.get("with") or {}).get("if-no-files-found") == "error"
stage_env = plan["steps"][p_promote_stage[0]].get("env") or {}
assert stage_env.get("BEFORE") == "${{ github.event.before }}" and stage_env.get("SHA") == "${{ github.sha }}"
stage_run = str(plan["steps"][p_promote_stage[0]].get("run") or "")
for needle in ('git diff --quiet "$BEFORE" "$SHA" -- .github/workflows/ci.yml turbo.json tests/ci/ package.json package-lock.json', "plan-check.sh stage-promoted .ci-out/promoted-cache"):
    assert needle in stage_run, f"ci.yml:plan: promotion missing {needle}"
assert "has_promoted_cache" in (plan.get("outputs") or {}), "ci.yml:plan: missing has_promoted_cache output"

plan_miss_steps = [s for s in (plan.get("steps") or []) if s.get("id") == "plan"]
assert len(plan_miss_steps) == 1, "ci.yml:plan: missing plan id step"
plan_miss_run = str(plan_miss_steps[0].get("run") or "")
assert 'select(.cache.status != "HIT")' in plan_miss_run and "select_group" in plan_miss_run, "ci.yml:plan: must filter shard tasks to cache misses"
assigned = ["e2e-load-1", "e2e-load-2", "e2e-load-3"]
for grp in ("fast", "host", "dist", "security", "saas", "public"):
    m = re.search(rf'^{grp}="([^"]+)"$', plan_miss_run, re.M)
    assert m, f"ci.yml:plan: missing {grp} shard task list"
    assigned.extend(m.group(1).split())
assert len(assigned) == len(set(assigned)), f"ci.yml:plan: duplicate tasks across shards: {assigned}"
assert set(assigned) == set(all_tasks), f"ci.yml:plan: shard partition mismatch: diff={set(all_tasks) ^ set(assigned)}"

# Task shard dependency & step ordering
for job_id in ("shard-fast", "shard-e2e-host", "shard-dist", "shard-security", "shard-load", "shard-saas", "shard-public"):
    j = ci_jobs[job_id]
    needs = j.get("needs") if isinstance(j.get("needs"), list) else [j.get("needs")]
    assert "plan" in needs, f"ci.yml:{job_id}: must need plan (install-scripts gate)"
    s_dl = step_indices(j, lambda s: str(s.get("uses") or "").startswith("actions/download-artifact") and (s.get("with") or {}).get("name") == "ci-plan")
    s_env = step_indices(j, lambda s: "cat .ci-out/flags.env" in str(s.get("run") or ""))
    s_run = step_indices(j, lambda s: "turbo run" in str(s.get("run") or ""))
    s_pack = step_indices(j, lambda s: s.get("name") == "Pack shard outputs")
    s_up = step_indices(j, lambda s: str(s.get("uses") or "").startswith("actions/upload-artifact") and str((s.get("with") or {}).get("name") or "").startswith("ci-shard-"))
    assert s_dl and s_env and s_run and s_pack and s_up, f"ci.yml:{job_id}: missing shard lifecycle step"
    assert s_dl[0] < s_env[0] < s_run[0] < s_pack[0] < s_up[0], f"ci.yml:{job_id}: shard step order violated"
    assert 'select(.cache.status != "HIT")' in str(j["steps"][s_pack[0]].get("run") or ""), f"ci.yml:{job_id}: Pack shard outputs must pack only misses"

# Final ci job ordering
ci_job = ci_jobs["ci"]
c_dl_plan = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/download-artifact") and (s.get("with") or {}).get("name") == "ci-plan")
c_dl_promoted = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/download-artifact") and (s.get("with") or {}).get("name") == "ci-plan-promoted-cache")
c_restore = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/cache/restore"))
c_dl_shards = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/download-artifact") and (s.get("with") or {}).get("pattern") == "ci-shard-*")
c_merge = step_indices(ci_job, lambda s: "merged.json" in str(s.get("run") or ""))
c_check = step_indices(ci_job, lambda s: "plan-check.sh check" in str(s.get("run") or ""))
c_sbom_replay = step_indices(ci_job, lambda s: "turbo run sbom --dry=json" in str(s.get("run") or ""))
c_sbom_upload = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/upload-artifact") and (s.get("with") or {}).get("name") == "sbom" and (s.get("with") or {}).get("if-no-files-found") == "error")
c_promote = step_indices(ci_job, lambda s: s.get("name") == "Promote validated pull request cache")
c_prune = step_indices(ci_job, lambda s: "-mtime +14 -delete" in str(s.get("run") or ""))
c_save = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/cache/save"))
c_export = step_indices(ci_job, lambda s: "plan-check.sh export" in str(s.get("run") or ""))
c_up_cache = step_indices(ci_job, lambda s: str(s.get("uses") or "").startswith("actions/upload-artifact") and (s.get("with") or {}).get("name") == "turbo-cache")
assert all([c_dl_plan, c_restore, c_dl_shards, c_merge, c_check, c_sbom_replay, c_sbom_upload, c_promote, c_prune, c_save, c_export, c_up_cache]), "ci.yml:ci: missing final job step"
assert len(c_restore) == 1, f"ci.yml:ci: expected exactly one cache restore, got {len(c_restore)}"
assert c_dl_plan[0] < c_merge[0] and c_restore[0] < c_merge[0] and c_dl_shards[0] < c_merge[0], "ci.yml:ci: downloads/restore must precede merge"
assert c_dl_promoted and c_dl_promoted[0] < c_promote[0]
promoted_dl_if = " ".join(str(ci_job["steps"][c_dl_promoted[0]].get("if") or "").split())
promote_if = " ".join(str(ci_job["steps"][c_promote[0]].get("if") or "").split())
for cond in ("github.event_name == 'push'", "github.ref == 'refs/heads/main'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'false'", "vars.GITFACET_CI_IMPORT_PR_CACHE != 'strict'", "needs.plan.outputs.has_promoted_cache == 'true'"):
    assert cond in promoted_dl_if and cond in promote_if, f"ci.yml:ci: promoted cache missing guard {cond}"
merge_run = str((ci_job["steps"][c_merge[0]]).get("run") or "")
assert "Missing shard results" in merge_run and "imported-hashes" in merge_run, "ci.yml:ci: merge must verify shard execution or cache proof before marking HIT"
assert c_merge[0] < c_check[0] < c_sbom_replay[0] < c_sbom_upload[0] < c_promote[0] < c_prune[0] < c_save[0], "ci.yml:ci: merge -> plan-check -> sbom replay/upload -> promote -> prune -> save order violated"
promote_run = str(ci_job["steps"][c_promote[0]].get("run") or "")
assert "plan-check.sh promote .ci-promoted" in promote_run, f"ci.yml:ci: unexpected promote run: {promote_run!r}"
plan_check_text = pathlib.Path("tests/ci/plan-check.sh").read_text(encoding="utf-8")
for needle in ("stage-promoted", "promote", "outputs", "turbo-[a-z0-9-]+\\.log", "zstd", "is_symlink", "shutil.copy2"):
    assert needle in plan_check_text, f"tests/ci/plan-check.sh missing {needle}"
assert "ci-plan-promoted-cache" not in json.dumps({k:v for k,v in ci_jobs.items() if k.startswith("shard-")}), "ci.yml: shards must not download promoted cache"
assert c_check[0] < c_export[0] < c_up_cache[0], "ci.yml:ci: plan-check -> export -> upload turbo-cache order violated"
for idx in (c_prune[0], c_save[0]):
    cond = " ".join(str(ci_job["steps"][idx].get("if") or "").split())
    assert "refs/heads/main" in cond and cond == "(github.event_name == 'push' || github.event_name == 'workflow_dispatch') && github.ref == 'refs/heads/main'", f"ci.yml:ci: main cache step not strictly gated on main: {cond!r}"
# Cargo cache sharing is deliberate. Only shard-fast may save, and only when Rust is planned on main.
rust_steps = [
    (job_id, step) for job_id, job in ci_jobs.items() for step in (job.get("steps") or [])
    if str(step.get("uses") or "").startswith("Swatinem/rust-cache")
]
assert len(rust_steps) == 5, f"ci.yml: expected four rust-cache steps, got {len(rust_steps)}"
assert not any(job_id == "shard-load" for job_id, _ in rust_steps), "ci.yml: load shards must not install or cache Rust"
for job_id, step in rust_steps:
    with_ = step.get("with") or {}
    assert with_.get("shared-key") == "rust-server-cli", f"ci.yml:{job_id}: shared Rust cache key"
    save = str(with_.get("save-if") or "")
    if job_id == "shard-fast":
        assert "github.ref == 'refs/heads/main'" in save and "server-rust" in save and "cli-rust" in save
    else:
        assert with_.get("save-if") in (False, "false"), f"ci.yml:{job_id}: only shard-fast may save Rust cache"
public_prepare = workflows["cd-public-pr.yml"]["jobs"]["prepare"]
public_rust = [s for s in public_prepare.get("steps") or [] if str(s.get("uses") or "").startswith("Swatinem/rust-cache")]
assert len(public_rust) == 1 and (public_rust[0].get("with") or {}).get("shared-key") == "rust-server-cli"
assert (public_rust[0].get("with") or {}).get("save-if") in (False, "false")

# Endurance suite remains in the release deployment chain.
# Endurance suite (josh pack maintenance): runs in cd-e2e-live on the release image, before the
# live suite, so it gates every deployment.
e2e_live = workflows["cd-e2e-live.yml"]["jobs"]
live_runs = [str(s.get("run") or "") for s in e2e_live["live"]["steps"]]
assert any(str(s.get("name") or "") == "Download verified release image from cd-dist" for s in e2e_live["live"]["steps"]), "cd-e2e-live: image promotion download"
assert all(token in " ".join(live_runs) for token in (
    "grep -Eq '^[0-9a-f]{64}  git-acl-release\\.tar\\.gz$'",
    "[ \"$(wc -l <\"$IMAGE_DIR/git-acl-release.tar.gz.sha256\")\" -eq 1 ]",
    "sha256sum --strict --quiet -c git-acl-release.tar.gz.sha256",
)), "cd-e2e-live: strict image checksum verification"
assert "IMAGE_SHA256" not in " ".join(live_runs), "cd-e2e-live: no redundant image checksum sidecar"
live_build = [s for s in e2e_live["live"]["steps"] if str(s.get("uses") or "").startswith("docker/build-push-action")]
assert live_build and "workflow_dispatch" in str(live_build[0].get("if") or ""), "cd-e2e-live: chained path must not rebuild"
live_buildx = [s for s in e2e_live["live"]["steps"] if str(s.get("uses") or "").startswith("docker/setup-buildx-action")]
assert live_buildx and "github.event_name == 'workflow_dispatch'" in str(live_buildx[0].get("if") or ""), "cd-e2e-live: chained path skips buildx setup"
live_cache = next(s for s in e2e_live["live"]["steps"] if str(s.get("uses") or "").startswith("Swatinem/rust-cache"))
assert (live_cache.get("with") or {}).get("save-if") in (False, "false"), "cd-e2e-live: Rust cache read-only"
endurance = [i for i, r in enumerate(live_runs) if "ENDURANCE_IMAGE=git-acl-release:live" in r and "run-endurance.sh" in r]
live_suite = [i for i, r in enumerate(live_runs) if "run-cd-live-github.sh" in r and "--reset-only" not in r]
assert endurance and live_suite and endurance[0] < live_suite[0], "cd-e2e-live:live: endurance suite before live suite"

# Deploy chain: skipping is an explicit decision of a `scope` step/job, never a silent default.
assert package.get("outputs", {}).get("changed"), "cd-dist:package must output changed"
assert "needs.package.outputs.changed == 'true'" in " ".join(str(publish.get("if") or "").split()), (
    "cd-dist:publish only for a new release"
)
for wf_name, job_id in (("cd-e2e-live.yml", "live"), ("cd-demo.yml", "build"), ("cd-public-pr.yml", "prepare")):
    job = workflows[wf_name]["jobs"][job_id]
    assert job.get("needs") in ("scope", ["scope"]), f"{wf_name}:{job_id} needs scope"
    assert "needs.scope.outputs.ship == 'true'" in " ".join(str(job.get("if") or "").split()), (
        f"{wf_name}:{job_id} must run only for a new release"
    )
    scope_runs = " ".join(str(s.get("run") or "") for s in workflows[wf_name]["jobs"]["scope"]["steps"])
    assert '"dist-release"' in scope_runs, f"{wf_name}:scope must look for the dist-release artifact"

# cd-dist skips only a release that cd-demo recorded as deployed, and needs full history for
# the ancestry check against the released commit.
pkg_checkout = [s for s in package["steps"] if str(s.get("uses") or "").startswith("actions/checkout")]
assert pkg_checkout and (pkg_checkout[0].get("with") or {}).get("fetch-depth") == 0, "cd-dist:package fetch-depth 0"
assert (package.get("permissions") or {}).get("actions") == "read", "cd-dist:package reads cd-demo runs"
marker = [s for s in deploy["steps"] if str(s.get("uses") or "").startswith("actions/upload-artifact")]
assert marker and "deployed-release" in str(marker[0].get("if") or "") + str(marker[0].get("with") or {}) + deploy_runs, (
    "cd-demo:deploy must record the deployed release"
)
# The marker vouches for a release that passed cd-e2e-live: never from a manual run (it deploys the
# dist/release on main, published before cd-e2e-live), and only once the apply succeeded (OpenTofu
# waits for the Railway deployment to be healthy).
record = [s for s in deploy["steps"] if s.get("id") == "marker"]
assert record and "github.event_name == 'workflow_run'" in str(record[0].get("if") or ""), (
    "cd-demo: deployed-release marker only for chained (workflow_run) deployments"
)
deploy_step = [s for s in deploy["steps"] if s.get("id") == "deploy"]
assert deploy_step and "tofu -chdir=infra/envs/oss-demo apply" in str(deploy_step[0].get("run") or ""), (
    "cd-demo:deploy must apply infra/envs/oss-demo"
)
assert "steps.deploy.outcome == 'success'" in str(record[0].get("if") or ""), (
    "cd-demo: marker only after a successful apply"
)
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
scope_step = [s for s in package["steps"] if s.get("id") == "scope"]
assert scope_step, "cd-dist:package scope step"
(out / "cd-dist-scope.sh").write_text(str(scope_step[0]["run"]), encoding="utf-8")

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

print("Workflow invariants OK:", sorted(workflows.keys()))
PY

echo "=== 2b. Release scope (scratch repository, stubbed gh) ==="
# Runs the `scope` step of cd-dist.yml as written in the workflow. gh is replaced by a stub
# answering from STUB_* variables (already filtered, as --jq would); STUB_FAIL=1 makes every API
# call fail.
scratch="$WF_SCRIPTS/repo"
mkdir -p "$WF_SCRIPTS/bin" "$scratch"
cat >"$WF_SCRIPTS/bin/gh" <<'STUB'
#!/usr/bin/env bash
[ "${STUB_FAIL:-0}" = 1 ] && { echo "stub gh: API error" >&2; exit 1; }
url="$2"
case "$url" in
  *actions/workflows/cd-demo.yml/runs*) printf '%b' "${STUB_DEMO_RUNS:-}" ;;
  */actions/runs/*/artifacts) printf '%s\n' "${STUB_ARTIFACT:-}" ;;
  *) echo "stub gh: unexpected call $*" >&2; exit 1 ;;
esac
STUB
chmod +x "$WF_SCRIPTS/bin/gh"

g() { git -C "$scratch" -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false "$@"; }
commit_file() { # commit_file PATH CONTENT -> prints new commit
  mkdir -p "$scratch/$(dirname "$1")"
  printf '%s\n' "$2" >"$scratch/$1"
  g add -- "$1" && g commit -q -m "edit $1" && g rev-parse HEAD
}
g init -q -b main
c0=$(commit_file server/src.rs base)
commit_file web/page.ts base >/dev/null
commit_file tests/phase0/versions.env JOSH_TAG=a >/dev/null
c0=$(commit_file tests/phase0/upstream/Dockerfile base)
s=$(commit_file server/src.rs release)                    # released commit S
rel=$(commit_file dist/release/DIST_MANIFEST.txt "source_commit=$s")
web=$(commit_file web/page.ts after-release)              # unrelated merge after S
g update-ref refs/remotes/origin/main "$web"

expect() { # expect LABEL OUTPUT WORD...
  local label=$1 o=$2 w
  shift 2
  for w in "$@"; do
    case " $o " in *" $w "*) ;; *) echo "FAIL $label: expected $w in: $o" >&2; exit 1 ;; esac
  done
  echo "ok  $label: $o"
}
dist_scope() { # dist_scope HEAD -> "changed=..." or "exit=N"
  local o rc=0
  o=$(cd "$scratch" && env PATH="$WF_SCRIPTS/bin:$PATH" EVENT_NAME=workflow_run HEAD_SHA="$1" GH_TOKEN=x \
    GITHUB_REPOSITORY=o/r GITHUB_OUTPUT=/dev/stdout bash "$WF_SCRIPTS/cd-dist-scope.sh" 2>&1) || rc=$?
  if [ "$rc" -ne 0 ]; then printf 'exit=%s\n' "$rc"; else printf '%s\n' "$o" | grep -E '^changed=' | tail -n 1; fi
}
# Finding 2: an unrelated merge skips the rebuild only when S was deployed.
expect "cd-dist: web only, S deployed" "$(STUB_DEMO_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$web")" changed=false
expect "cd-dist: web only, last deploy failed" "$(STUB_DEMO_RUNS='9 failure\n8 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$web")" changed=true
expect "cd-dist: web only, deployed release is older" "$(STUB_DEMO_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$c0" dist_scope "$web")" changed=true
expect "cd-dist: web only, API error" "$(STUB_FAIL=1 dist_scope "$web")" changed=true
# Finding 1 (cd-dist side): a josh version bump is shipped.
g checkout -q main
josh=$(commit_file tests/phase0/versions.env JOSH_TAG=c)
g update-ref refs/remotes/origin/main "$josh"
expect "cd-dist: tests/phase0 change" "$(STUB_DEMO_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$josh")" changed=true
# Finding 4: a re-run on a commit older than the release is refused.
expect "cd-dist: re-run of an older commit" "$(STUB_DEMO_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$c0")" exit=1
: "$rel"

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

cmp_docs='{"status":"ahead","behind_by":0,"ahead_by":1,"commits":[{}],"files":[{"filename":"docs/ci.md"},{"filename":"openspec/specs/x.md"},{"filename":"dist/release/DIST_MANIFEST.txt"},{"filename":".agents/skills/s/SKILL.md"}]}'
expect "cd-saas: docs/openspec/dist-release only" \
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

rm -rf "$WF_SCRIPTS"
trap - EXIT

echo "=== 2c. AI reviewer unit tests (scripts/ai-review) ==="
python3 -m unittest discover -s scripts/ai-review/tests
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
    -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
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
    -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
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
