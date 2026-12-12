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
#    - cd-dist and cd-railway: triggered via workflow_run only after a push to main on this repo;
#      cd-railway build job in production environment, checksums verified (sha256sum -c)
#    - no Docker build pushes to a public registry (push: true forbidden)
#    - ci.yml: single `ci` job (one runner, `runs-on` from the GITFACET_CI_RUNNER variable) with
#      rust-toolchain, running every task of tests/ci/tasks.sh through Turborepo; the tasks hold the
#      security gates (cargo audit/deny, npm audit, trivy, actionlint, zizmor), test suites on the
#      image built once, SBOM and public export; no continue-on-error
#    - AI reviewer in the ci job: starts right after checkout and publishes in the last step; the
#      OpenRouter key appears in the start step only, never at job or workflow level
#    - endurance suite in cd-e2e-live on the release image, before the live suite (gates deploys)
#    - deploy chain skipped only through an explicit `scope` decision: cd-dist publishes only a
#      new release, cd-e2e-live/cd-railway/cd-public-pr run their work only when one exists
#    - behaviour of the cd-dist release scope, on a scratch repository with a stubbed gh: an
#      undeployed release is rebuilt, and a commit older than the release is refused (which ci.yml
#      tasks a change re-runs is checked by tests/ci/verify-task-graph.sh)
#    - AI reviewer unit tests (scripts/ai-review/tests, standard library only)
# 3. If VERIFY_DOCKER_IMAGE is set: container smoke tests (without GITACL_REPO, GITHUB_REPO URL
#    without .git, and Clerk Railway profile with OIDC_ORG_ID without ORG_DOMAIN or OIDC_AUDIENCES).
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
assert {"ci.yml", "cd-dist.yml", "cd-railway.yml"}.issubset(workflows.keys()), workflows.keys()

import re

# A workflow started by workflow_run after another workflow_run-started one (cd-e2e-live, cd-railway,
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

# cd-railway: chained after cd-e2e-live, same branch/repo guards; build (production environment)
# verifies checksums without re-assembly and builds the image, deploy applies it with OpenTofu.
cd_railway_wf = workflows["cd-railway.yml"]
wr_on = cd_railway_wf.get("on", cd_railway_wf.get(True, {})).get("workflow_run") or {}
assert wr_on.get("workflows") == ["cd-e2e-live"], f"cd-railway must follow cd-e2e-live: {wr_on}"
build = cd_railway_wf["jobs"]["build"]
deploy = cd_railway_wf["jobs"]["deploy"]
guarded("cd-railway.yml", "build", build)
guarded("cd-railway.yml", "deploy", deploy)
guarded("cd-e2e-live.yml", "live", workflows["cd-e2e-live.yml"]["jobs"]["live"])
guarded("cd-saas.yml", "gate", workflows["cd-saas.yml"]["jobs"]["gate"])
assert build.get("environment") == "production", "cd-railway:build production environment"
build_runs = " ".join(str(s.get("run") or "") for s in build["steps"])
assert "sha256sum" in build_runs and "-c DIST_SHA256SUMS" in build_runs, "cd-railway: sha256sum -c"
assert "assemble.sh" not in build_runs, "cd-railway: no re-assembly"
assert "needs.scope.outputs.ship == 'true'" in " ".join(str(deploy.get("if") or "").split()), (
    "cd-railway:deploy must run only for a new release"
)
deploy_runs = " ".join(str(s.get("run") or "") for s in deploy["steps"])

# ci.yml: single `ci` job on one runner, Rust toolchain for test suites, blocking security gates.
ci_jobs = workflows["ci.yml"]["jobs"]
assert list(ci_jobs) == ["ci"], f"ci.yml: a single job named ci, found {list(ci_jobs)}"
assert ci_jobs["ci"].get("runs-on") == "${{ vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}", (
    "ci.yml:ci runs-on from the GITFACET_CI_RUNNER variable, ubuntu-latest by default"
)
for job_id, job in ci_jobs.items():
    assert job.get("continue-on-error") in (None, False), f"ci.yml:{job_id} continue-on-error"
    for step in job.get("steps") or []:
        assert step.get("continue-on-error") in (None, False), (
            f"ci.yml:{job_id}: step has continue-on-error: {step.get('name') or step.get('run')}"
        )
ci_steps = ci_jobs["ci"].get("steps") or []
ci_uses = [str(s.get("uses") or "") for s in ci_steps]
ci_runs = " ".join(str(s.get("run") or "") for s in ci_steps)
# The task commands live in tests/ci/tasks.sh, run by Turborepo from ci.yml.
tasks_text = pathlib.Path("tests/ci/tasks.sh").read_text(encoding="utf-8")
assert "turbo run" in ci_runs and "tests/ci/tasks.sh list" in ci_runs, "ci.yml:ci runs every task through turbo"
all_tasks = subprocess.check_output(["bash", "tests/ci/tasks.sh", "list"], text=True).split() + ["sbom"]
turbo_tasks = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8"))["tasks"]
scripts = json.loads(pathlib.Path("package.json").read_text(encoding="utf-8"))["scripts"]
assert sorted(turbo_tasks) == sorted(all_tasks), f"turbo.json tasks {sorted(turbo_tasks)} != tasks.sh {sorted(all_tasks)}"
for t in all_tasks:
    assert scripts.get(t) == f"bash tests/ci/tasks.sh run {t}", f"package.json script {t}"
    assert re.search(rf"^task_{re.escape(t)}\(\)", tasks_text, re.M), f"tests/ci/tasks.sh: task_{t} missing"
# Only the tasks listed in UNCACHED_TASKS (tests/ci/tasks.sh: calls to an outside service, such as
# an automated reviewer) may opt out of the result cache.
uncached = subprocess.check_output(["bash", "tests/ci/tasks.sh", "uncached"], text=True).split()
for t, cfg in turbo_tasks.items():
    if "cache" in cfg:
        assert t in uncached and cfg["cache"] is False, f"turbo.json:{t}: only UNCACHED_TASKS may set cache"
# Environment: strict mode, so a task sees only the variables passed to every task plus its own
# passThroughEnv. A variable declared for one task (a reviewer's API key) must not also be
# matched by a variable passed to every task, nor be declared by another task.
turbo_cfg = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8"))
assert turbo_cfg.get("envMode") == "strict", "turbo.json: envMode must be strict"
shared_env = turbo_cfg.get("globalPassThroughEnv", []) + turbo_cfg.get("globalEnv", [])
owner = {}
for t, cfg in turbo_tasks.items():
    for v in cfg.get("passThroughEnv", []) + cfg.get("env", []):
        assert "*" not in v, f"turbo.json:{t}: per-task variable {v} must be an exact name"
        assert not any(fnmatch.fnmatchcase(v, g) for g in shared_env), (
            f"turbo.json:{t}: {v} is also passed to every task by {shared_env}"
        )
        if v in cfg.get("passThroughEnv", []):
            assert owner.setdefault(v, t) == t, f"turbo.json: {v} passed to both {owner[v]} and {t}"
# Plan and run: the job compares their hashes, exports this run's entries by the run's hashes,
# re-runs published tasks rather than taking them from an imported pull request cache, and checks
# the lockfiles for install scripts before the first install.
step_runs = [str(s.get("run") or "") for s in ci_steps]
idx = lambda needle: next((i for i, r in enumerate(step_runs) if needle in r), None)
assert idx("plan-check.sh check") is not None and idx("plan-check.sh check") > idx("turbo run \"${tasks[@]}\""), (
    "ci.yml:ci: Plan and run hashes compared after the run"
)
assert idx("plan-check.sh export") is not None and ".ci-out/plan.json" not in step_runs[idx("plan-check.sh export")], (
    "ci.yml:ci: export by the run's hashes"
)
assert "tests/ci/tasks.sh published" in step_runs[idx("--dry=json")] and "turbo-imported" in step_runs[idx("--dry=json")], (
    "ci.yml:ci: Plan re-runs published tasks imported from a pull request"
)
assert idx("tasks.sh install-scripts") is not None and idx("tasks.sh install-scripts") < idx("npm ci"), (
    "ci.yml:ci: lockfiles checked for install scripts before the first install"
)
published = subprocess.check_output(["bash", "tests/ci/tasks.sh", "published"], text=True).split()
assert "sbom" in published, "tests/ci/tasks.sh: sbom is published (release artifact)"
lockfiles = set(subprocess.check_output(["git", "ls-files", "*package-lock.json", "package-lock.json"], text=True).split())
assert all(f in tasks_text for f in lockfiles), f"tests/ci/tasks.sh LOCKFILES must list {sorted(lockfiles)}"
ci_runs = ci_runs + " " + tasks_text
assert any(u.startswith("dtolnay/rust-toolchain") for u in ci_uses), "ci.yml:ci must install dtolnay/rust-toolchain"
for s in ci_steps:
    if str(s.get("uses") or "").startswith("actions/checkout"):
        assert (s.get("with") or {}).get("persist-credentials") is False, "ci.yml:ci persist-credentials"
for needle in (
    "cargo audit", "cargo deny", "npm audit", "trivy config", "actionlint", "zizmor",
    "run-security.sh", "trivy image --exit-code 1", "--scanners secret",
    "cyclonedx", "SECURITY_IMAGE=git-acl-dist:ci", "verify-public-export.sh",
):
    assert needle in ci_runs, f"ci.yml:ci: missing '{needle}'"
# All ${{ ... }} interpolations pass via env:, never directly in run:.
for s in ci_steps:
    assert "${{" not in str(s.get("run") or ""), f"ci.yml:ci: direct interpolation in run: {s.get('name')}"

# Endurance suite (josh pack maintenance): runs in cd-e2e-live on the release image, before the
# live suite, so it gates every deployment.
e2e_live = workflows["cd-e2e-live.yml"]["jobs"]
live_runs = [str(s.get("run") or "") for s in e2e_live["live"]["steps"]]
endurance = [i for i, r in enumerate(live_runs) if "ENDURANCE_IMAGE=git-acl-release:live" in r and "run-endurance.sh" in r]
live_suite = [i for i, r in enumerate(live_runs) if "run-cd-live-github.sh" in r and "--reset-only" not in r]
assert endurance and live_suite and endurance[0] < live_suite[0], "cd-e2e-live:live: endurance suite before live suite"

# Deploy chain: skipping is an explicit decision of a `scope` step/job, never a silent default.
assert package.get("outputs", {}).get("changed"), "cd-dist:package must output changed"
assert "needs.package.outputs.changed == 'true'" in " ".join(str(publish.get("if") or "").split()), (
    "cd-dist:publish only for a new release"
)
for wf_name, job_id in (("cd-e2e-live.yml", "live"), ("cd-railway.yml", "build"), ("cd-public-pr.yml", "prepare")):
    job = workflows[wf_name]["jobs"][job_id]
    assert job.get("needs") in ("scope", ["scope"]), f"{wf_name}:{job_id} needs scope"
    assert "needs.scope.outputs.ship == 'true'" in " ".join(str(job.get("if") or "").split()), (
        f"{wf_name}:{job_id} must run only for a new release"
    )
    scope_runs = " ".join(str(s.get("run") or "") for s in workflows[wf_name]["jobs"]["scope"]["steps"])
    assert '"dist-release"' in scope_runs, f"{wf_name}:scope must look for the dist-release artifact"

# cd-dist skips only a release that cd-railway recorded as deployed, and needs full history for
# the ancestry check against the released commit.
pkg_checkout = [s for s in package["steps"] if str(s.get("uses") or "").startswith("actions/checkout")]
assert pkg_checkout and (pkg_checkout[0].get("with") or {}).get("fetch-depth") == 0, "cd-dist:package fetch-depth 0"
assert (package.get("permissions") or {}).get("actions") == "read", "cd-dist:package reads cd-railway runs"
marker = [s for s in deploy["steps"] if str(s.get("uses") or "").startswith("actions/upload-artifact")]
assert marker and "deployed-release" in str(marker[0].get("if") or "") + str(marker[0].get("with") or {}) + deploy_runs, (
    "cd-railway:deploy must record the deployed release"
)
# The marker vouches for a release that passed cd-e2e-live: never from a manual run (it deploys the
# dist/release on main, published before cd-e2e-live), and only once the apply succeeded (OpenTofu
# waits for the Railway deployment to be healthy).
record = [s for s in deploy["steps"] if s.get("id") == "marker"]
assert record and "github.event_name == 'workflow_run'" in str(record[0].get("if") or ""), (
    "cd-railway: deployed-release marker only for chained (workflow_run) deployments"
)
deploy_step = [s for s in deploy["steps"] if s.get("id") == "deploy"]
assert deploy_step and "tofu -chdir=infra/envs/oss-demo apply" in str(deploy_step[0].get("run") or ""), (
    "cd-railway:deploy must apply infra/envs/oss-demo"
)
assert "steps.deploy.outcome == 'success'" in str(record[0].get("if") or ""), (
    "cd-railway: marker only after a successful apply"
)
# AI reviewer (docs/ai-reviewer.md): the trusted source is staged from the base commit, then the
# start step is the only place the OpenRouter key appears; the publish step is the last step and
# holds only the GitHub token. All three steps stay in the main ci job. No separate reviewer workflow.
assert not [n for n in workflows if n.startswith("ai-review")], "ai-review: no separate workflow"
ci_wf = workflows["ci.yml"]
ci_job = ci_wf["jobs"]["ci"]
assert ci_job.get("permissions") == {"contents": "read", "actions": "read", "pull-requests": "write"}, ci_job.get("permissions")
KEY = "secrets.OPENROUTER_API_KEY"
assert KEY not in json.dumps(ci_wf.get("env") or {}) and KEY not in json.dumps(ci_job.get("env") or {}), (
    "ai-review: the OpenRouter key never at workflow or job level"
)
key_steps = [i for i, s in enumerate(ci_steps) if KEY in json.dumps(s)]
assert key_steps == [2], f"ai-review: the key must appear in the start step only: {key_steps}"
stage_step, start_step, publish_step = ci_steps[1], ci_steps[2], ci_steps[-1]
stage_index = ci_steps.index(stage_step)
start_index = ci_steps.index(start_step)
tasks_index = next(i for i, s in enumerate(ci_steps) if s.get("name") == "Run tasks (Turborepo)")
publish_index = ci_steps.index(publish_step)
assert stage_index < start_index < tasks_index < publish_index, (
    "ai-review: trusted start must finish before PR tasks, and publish must remain last"
)
assert str(ci_steps[0].get("uses") or "").startswith("actions/checkout"), "ci.yml: checkout first"
assert stage_step.get("name") == "ai-review — stage trusted implementation"
assert stage_step.get("id") == "ai-review-stage"
stage_run = str(stage_step.get("run") or "")
assert '/usr/bin/git show "$REVIEW_BASE_SHA:scripts/ai-review/review.py"' in stage_run
assert '/usr/bin/git show "$REVIEW_BASE_SHA:scripts/ai-review/review-agent.md"' in stage_run
assert "review_py_gzip_b64<<AI_REVIEW_SOURCE" in stage_run
assert "review_agent_gzip_b64<<AI_REVIEW_PROMPT" in stage_run
assert "review_repo=" in stage_run and "review_pr=" in stage_run and "review_head=" in stage_run
assert "/usr/bin/gzip -c \"$REVIEW_SOURCE/review.py\"" in stage_run
assert "/usr/bin/gzip -c \"$REVIEW_SOURCE/review-agent.md\"" in stage_run
assert "/usr/bin/base64 -w0" in stage_run
assert stage_step.get("if") == "github.event_name == 'pull_request'"
assert start_step.get("id") == "ai-review-start"
start_run = str(start_step.get("run") or "")
assert "/usr/bin/base64 --decode" in start_run and "/usr/bin/gzip --decompress" in start_run
assert "/usr/bin/python3 -I \"$REVIEW_SOURCE/review.py\" start --work \"$REVIEW_WORK\" --prompt \"$REVIEW_SOURCE/review-agent.md\"" in start_run
assert "write_start_error" in start_run
assert "/usr/bin/openssl genrsa 2048" in start_run
assert "review_result_public_key" in start_run
assert 'REVIEW_RESULT_PRIVATE_KEY="$review_private_key_b64"' in start_run
assert "emit_review_output review_status" in start_run and "emit_review_output review_deadline" in start_run and "emit_review_output review_pid" in start_run
assert "start_failed=0" in start_run and '[ "$start_failed" -eq 0 ] && !' in start_run
assert "exit 0" in start_run
assert start_step.get("if") == "github.event_name == 'pull_request'", start_step.get("if")
publish_run = str(publish_step.get("run") or "")
decode_source = publish_run.index("/usr/bin/base64 --decode")
execute_publish = publish_run.index('printf \'%s\\n\' "$trusted_review" | /usr/bin/setsid /usr/bin/env -i')
assert '/usr/bin/python3 -I - publish --work "$REVIEW_WORK"' in publish_run
assert decode_source < execute_publish, "ai-review: publish decoding must precede execution"
assert "git show" not in publish_run and "git cat-file" not in publish_run, (
    "ai-review: publish must not read the task-writable Git store"
)
assert "REVIEW_SOURCE" not in publish_run, "ai-review: publish must not use the staged source path"
assert "state.json" not in publish_run, "ai-review: publish must not trust task-writable state.json"
assert "/usr/bin/env -i" in publish_run
assert "/usr/bin/setsid /usr/bin/env -i" in publish_run
assert 'REVIEW_RESULT_PUBLIC_KEY="$REVIEW_RESULT_PUBLIC_KEY"' in publish_run
assert "[ -x /usr/bin/setsid ]" in publish_run
assert "report_source_error" in publish_run
assert "could not decode the trusted reviewer captured before CI tasks" in publish_run
assert "TRUSTED_REVIEW_STATUS" in (publish_step.get("env") or {}) and "TRUSTED_REVIEW_HEAD" in (publish_step.get("env") or {})
for trusted_name in ("REPO", "PR", "HEAD", "STATUS", "SKIP", "MESSAGE", "DEADLINE", "PID", "MODEL", "MAX_SECONDS"):
    assert f'TRUSTED_REVIEW_{trusted_name}="$TRUSTED_REVIEW_{trusted_name}"' in publish_run
assert "REVIEW_SOURCE" not in (publish_step.get("env") or {})
assert "trusted_prompt" not in publish_run and "TRUSTED_REVIEW_AGENT_GZIP_B64" not in publish_run
assert set((publish_step.get("env") or {})) == {
    "GH_TOKEN", "REVIEW_WORK", "TRUSTED_REVIEW_GZIP_B64", "TRUSTED_REVIEW_REPO", "TRUSTED_REVIEW_PR",
    "TRUSTED_REVIEW_HEAD", "TRUSTED_REVIEW_STATUS", "TRUSTED_REVIEW_SKIP", "TRUSTED_REVIEW_MESSAGE",
    "TRUSTED_REVIEW_DEADLINE", "TRUSTED_REVIEW_PID", "TRUSTED_REVIEW_MODEL", "TRUSTED_REVIEW_MAX_SECONDS",
    "REVIEW_RESULT_PUBLIC_KEY", "PATH",
    "GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL", "GIT_PAGER", "GITHUB_EVENT_PATH", "BASH_ENV", "ENV",
    "LD_PRELOAD", "LD_LIBRARY_PATH", "PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP"
}, publish_step.get("env")
assert (publish_step.get("env") or {}).get("PATH") == "/usr/bin:/bin"
assert (publish_step.get("env") or {}).get("BASH_ENV") == "/dev/null"
assert (publish_step.get("env") or {}).get("ENV") == "/dev/null"
assert (publish_step.get("env") or {}).get("LD_PRELOAD") == ""
assert (publish_step.get("env") or {}).get("LD_LIBRARY_PATH") == ""
assert (publish_step.get("env") or {}).get("PYTHONPATH") == ""
assert (publish_step.get("env") or {}).get("PYTHONHOME") == ""
assert (publish_step.get("env") or {}).get("PYTHONSTARTUP") == "/dev/null"
assert (publish_step.get("env") or {}).get("REVIEW_RESULT_PUBLIC_KEY") == (
    "${{ steps.ai-review-start.outputs.review_result_public_key }}"
)
for output_name, env_name in {
    "review_repo": "TRUSTED_REVIEW_REPO", "review_pr": "TRUSTED_REVIEW_PR", "review_head": "TRUSTED_REVIEW_HEAD",
}.items():
    assert (publish_step.get("env") or {}).get(env_name) == f"${{{{ steps.ai-review-stage.outputs.{output_name} }}}}"
for output_name, env_name in {
    "review_status": "TRUSTED_REVIEW_STATUS", "review_skip": "TRUSTED_REVIEW_SKIP",
    "review_message": "TRUSTED_REVIEW_MESSAGE", "review_deadline": "TRUSTED_REVIEW_DEADLINE",
    "review_pid": "TRUSTED_REVIEW_PID", "review_model": "TRUSTED_REVIEW_MODEL",
    "review_max_seconds": "TRUSTED_REVIEW_MAX_SECONDS",
}.items():
    assert (publish_step.get("env") or {}).get(env_name) == f"${{{{ steps.ai-review-start.outputs.{output_name} }}}}"
publish_if = " ".join(str(publish_step.get("if") or "").split())
assert "!cancelled()" in publish_if and "github.event_name == 'pull_request'" in publish_if, publish_if
assert stage_step.get("env", {}).get("REVIEW_BASE_SHA") == "${{ github.event.pull_request.base.sha }}"
assert "REVIEW_SOURCE" in (start_step.get("env") or {})
assert start_step.get("env", {}).get("TRUSTED_REVIEW_GZIP_B64") == (
    "${{ steps.ai-review-stage.outputs.review_py_gzip_b64 }}"
)
assert start_step.get("env", {}).get("TRUSTED_REVIEW_AGENT_GZIP_B64") == (
    "${{ steps.ai-review-stage.outputs.review_agent_gzip_b64 }}"
)
assert "REVIEW_RESULT_PRIVATE_KEY" not in (start_step.get("env") or {})
assert start_step.get("env", {}).get("REVIEW_WORK") == "${{ runner.temp }}/ai-review"
assert publish_step.get("env", {}).get("TRUSTED_REVIEW_GZIP_B64") == (
    "${{ steps.ai-review-stage.outputs.review_py_gzip_b64 }}"
)
assert "TRUSTED_REVIEW_AGENT_GZIP_B64" not in (publish_step.get("env") or {})
assert publish_step.get("env", {}).get("REVIEW_WORK") == "${{ runner.temp }}/ai-review"

# A corrupt runner output must become reviewer state and leave the step successful, so the task
# suite still runs and the final publish step can report the explicit cause.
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
  *actions/workflows/cd-railway.yml/runs*) printf '%b' "${STUB_RAILWAY_RUNS:-}" ;;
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
expect "cd-dist: web only, S deployed" "$(STUB_RAILWAY_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$web")" changed=false
expect "cd-dist: web only, last deploy failed" "$(STUB_RAILWAY_RUNS='9 failure\n8 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$web")" changed=true
expect "cd-dist: web only, deployed release is older" "$(STUB_RAILWAY_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$c0" dist_scope "$web")" changed=true
expect "cd-dist: web only, API error" "$(STUB_FAIL=1 dist_scope "$web")" changed=true
# Finding 1 (cd-dist side): a josh version bump is shipped.
g checkout -q main
josh=$(commit_file tests/phase0/versions.env JOSH_TAG=c)
g update-ref refs/remotes/origin/main "$josh"
expect "cd-dist: tests/phase0 change" "$(STUB_RAILWAY_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$josh")" changed=true
# Finding 4: a re-run on a commit older than the release is refused.
expect "cd-dist: re-run of an older commit" "$(STUB_RAILWAY_RUNS='9 success\n' STUB_ARTIFACT="deployed-release-$s" dist_scope "$c0")" exit=1
: "$rel"
rm -rf "$WF_SCRIPTS"
trap - EXIT

echo "=== 2c. AI reviewer unit tests (scripts/ai-review) ==="
python3 -m unittest discover -s scripts/ai-review/tests
fi

IMG="${VERIFY_DOCKER_IMAGE:-}"
if [ -n "$IMG" ]; then
  echo "=== 3. Container smoke tests ($IMG) ==="
  cleanup() {
    docker rm -f smoke-dev smoke-clerk >/dev/null 2>&1 || true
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

  # Clerk Railway profile (OIDC_ORG_ID, without ORG_DOMAIN or OIDC_AUDIENCES): /healthz=200, /ready=503,
  # discovery 200.
  docker run -d --name smoke-clerk -p 127.0.0.1:19091:19091 \
    -e IDENTITY_PROVIDER=oidc \
    -e OIDC_ISSUER=https://clerk.example.test \
    -e OIDC_CLI_CLIENT_ID=cli-test \
    -e OIDC_ORG_ID=org_test \
    -e GITHUB_REPO=https://github.com/test/repo \
    -e PUBLIC_URL=https://gw.example.test \
    -e PORT=19091 \
    -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
  hz=$(wait_http http://127.0.0.1:19091/healthz)
  rd=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19091/ready || true)
  wk=$(curl -fsS http://127.0.0.1:19091/.well-known/oauth-protected-resource)
  if [ "$hz" != 200 ] || [ "$rd" != 503 ] || ! printf '%s' "$wk" | python3 -c "import json,sys; d=json.load(sys.stdin); assert d['authorization_servers']==['https://clerk.example.test']; assert d['gitfacet_cli_client_id']=='cli-test'; assert d['resource']=='https://gw.example.test'"; then
    docker logs smoke-clerk
    echo "smoke-clerk failed: hz=$hz rd=$rd wk=$wk"
    exit 1
  fi
  docker rm -f smoke-clerk >/dev/null
  echo "Container smoke tests OK (no-repo, dev URL repo, Clerk Railway profile)"
fi
