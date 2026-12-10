#!/usr/bin/env bash
# Contrôles de non-régression CI/CD & packaging dist/ :
# 1. Syntaxe shell + shellcheck de dist/entrypoint.sh et dist/assemble.sh.
# 2. Invariants YAML des workflows GitHub Actions (docs/security/remediation-plan.md, A4 et § 9) :
#    - chaque `uses:` est épinglé sur une empreinte de commit de 40 caractères
#    - aucun `npm install -g` sans version exacte
#    - tout download-artifact avec run-id impose permissions.actions == read
#    - cd-dist : workflow en lecture, job package en lecture (persist-credentials: false), job
#      publish seul en écriture et sans script du dépôt, include-hidden-files: true
#    - cd-dist et cd-railway : lancement par workflow_run seulement après un push sur main de ce
#      dépôt ; cd-railway en environnement production, empreintes vérifiées (sha256sum -c)
#    - aucune construction Docker ne pousse vers un registre public (push: true interdit)
#    - ci.yml : un seul job `ci` (une machine) avec rust-toolchain, portes de sécurité (cargo
#      audit/deny, npm audit, trivy, actionlint, zizmor), bancs sur l'image construite une fois,
#      SBOM et export public ; aucun continue-on-error
# 3. Si VERIFY_DOCKER_IMAGE est défini : smoke tests conteneur (sans GITACL_REPO, GITHUB_REPO
#    en URL sans .git, et profil Clerk Railway avec OIDC_ORG_ID sans ORG_DOMAIN ni OIDC_AUDIENCES).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
cd "$REPO_ROOT"

echo "=== 1. Syntaxe et shellcheck ==="
sh -n dist/entrypoint.sh dist/assemble.sh
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -s sh dist/entrypoint.sh dist/assemble.sh
fi

echo "=== 2. Invariants des workflows GitHub Actions ==="
if command -v actionlint >/dev/null 2>&1; then
  actionlint .github/workflows/*.yml
fi

python3 - <<'PY'
import glob, json, pathlib, subprocess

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

SHA = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")
for name, wf in workflows.items():
    perms = wf.get("permissions") or {}
    text = pathlib.Path(".github/workflows", name).read_text(encoding="utf-8")
    for m in re.finditer(r"npm\s+(?:install|i)\b([^\n]*)", text):
        args = m.group(1)
        if re.search(r"(^|\s)(-g|--global)(\s|$)", args):
            pkgs = [a for a in args.split() if not a.startswith("-")]
            assert pkgs and all(re.search(r".@\d", p) for p in pkgs), (
                f"{name}: npm install -g sans version exacte : {m.group(0)}"
            )
    for job_id, job in (wf.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            uses = str(step.get("uses") or "")
            w = step.get("with") or {}
            if uses and not uses.startswith(("./", "docker://")):
                assert SHA.match(uses), f"{name}:{job_id}: action non épinglée par empreinte : {uses}"
            if uses.startswith("actions/download-artifact") and "run-id" in w:
                assert perms.get("actions") == "read", (
                    f"{name}:{job_id}: download-artifact avec run-id exige permissions.actions == read"
                )
            if uses.startswith("docker/build-push-action"):
                assert w.get("push") is False, f"{name}:{job_id}: push Docker doit rester false"

GUARDS = (
    "github.event.workflow_run.event == 'push'",
    "github.event.workflow_run.head_branch == 'main'",
    "github.event.workflow_run.head_repository.full_name == github.repository",
)
def guarded(wf_name, job_id, job):
    cond = " ".join(str(job.get("if") or "").split())
    for g in GUARDS:
        assert g in cond, f"{wf_name}:{job_id}: condition « {g} » absente"

# cd-dist : lecture par défaut, écriture réservée au job publish qui ne lance aucun script.
cd_dist = workflows["cd-dist.yml"]
assert (cd_dist.get("permissions") or {}).get("contents") == "read", "cd-dist : workflow en lecture"
package, publish = cd_dist["jobs"]["package"], cd_dist["jobs"]["publish"]
assert (package.get("permissions") or {}).get("contents") == "read", "cd-dist:package en lecture"
assert (publish.get("permissions") or {}).get("contents") == "write", "cd-dist:publish en écriture"
assert publish.get("needs") in ("package", ["package"]), "cd-dist:publish dépend de package"
for job_id, job in (("package", package), ("publish", publish)):
    guarded("cd-dist.yml", job_id, job)
for step in package["steps"]:
    if str(step.get("uses") or "").startswith("actions/checkout"):
        assert (step.get("with") or {}).get("persist-credentials") is False, "cd-dist:package persist-credentials"
for step in publish["steps"]:
    run = str(step.get("run") or "")
    assert not re.search(r"(^|[\s;&|(])(\./|bash\s|sh\s|source\s|\.\s)", run), (
        f"cd-dist:publish exécute un script : {run[:80]}"
    )
    assert not str(step.get("uses") or "").startswith("./"), "cd-dist:publish : action locale"
assert any("sha256sum" in str(s.get("run") or "") and "-c" in str(s.get("run") or "") for s in publish["steps"])
pkg_text = " ".join(str(s.get("run") or "") for s in package["steps"])
assert "DIST_SHA256SUMS" in pkg_text, "cd-dist:package doit produire DIST_SHA256SUMS"
up_steps = [s for s in package["steps"] if str(s.get("uses") or "").startswith("actions/upload-artifact")]
assert up_steps and (up_steps[0].get("with") or {}).get("include-hidden-files") is True

# cd-railway : chaîné après cd-e2e-live, mêmes gardes de branche/dépôt, environnement production,
# empreintes vérifiées, pas de ré-assemblage.
cd_railway_wf = workflows["cd-railway.yml"]
wr_on = cd_railway_wf.get("on", cd_railway_wf.get(True, {})).get("workflow_run") or {}
assert wr_on.get("workflows") == ["cd-e2e-live"], f"cd-railway doit suivre cd-e2e-live : {wr_on}"
deploy = cd_railway_wf["jobs"]["deploy"]
guarded("cd-railway.yml", "deploy", deploy)
guarded("cd-e2e-live.yml", "live", workflows["cd-e2e-live.yml"]["jobs"]["live"])
guarded("cd-saas.yml", "gate", workflows["cd-saas.yml"]["jobs"]["gate"])
assert deploy.get("environment") == "production", "cd-railway:deploy environnement production"
deploy_runs = " ".join(str(s.get("run") or "") for s in deploy["steps"])
assert "sha256sum" in deploy_runs and "-c DIST_SHA256SUMS" in deploy_runs, "cd-railway : sha256sum -c"
assert "assemble.sh" not in deploy_runs, "cd-railway : aucun ré-assemblage"

# ci.yml : un seul job `ci` sur une machine, chaîne Rust des bancs, portes de sécurité bloquantes.
ci_jobs = workflows["ci.yml"]["jobs"]
assert "ci" in ci_jobs, "job ci absent de ci.yml"
for job_id, job in ci_jobs.items():
    assert job.get("continue-on-error") in (None, False), f"ci.yml:{job_id} continue-on-error"
    for step in job.get("steps") or []:
        assert step.get("continue-on-error") in (None, False), (
            f"ci.yml:{job_id}: étape en continue-on-error : {step.get('name') or step.get('run')}"
        )
ci_steps = ci_jobs["ci"].get("steps") or []
ci_uses = [str(s.get("uses") or "") for s in ci_steps]
ci_runs = " ".join(str(s.get("run") or "") for s in ci_steps)
assert any(u.startswith("dtolnay/rust-toolchain") for u in ci_uses), "ci.yml:ci doit installer dtolnay/rust-toolchain"
for s in ci_steps:
    if str(s.get("uses") or "").startswith("actions/checkout"):
        assert (s.get("with") or {}).get("persist-credentials") is False, "ci.yml:ci persist-credentials"
for needle in (
    "cargo audit", "cargo deny", "npm audit", "trivy config", "actionlint", "zizmor",
    "run-security.sh", "site/scripts/ci.sh", "trivy image --exit-code 1", "--scanners secret",
    "cyclonedx", "SECURITY_IMAGE=git-acl-dist:ci", "ENDURANCE_IMAGE=git-acl-dist:ci",
    "verify-public-export.sh",
):
    assert needle in ci_runs, f"ci.yml:ci : « {needle} » absent"
# Toute interpolation ${{ … }} dans la détection passe par env:, jamais dans run:.
changes = [s for s in ci_steps if s.get("id") == "changes"]
assert changes and "${{" not in str(changes[0].get("run") or ""), "ci.yml:ci : étape changes sans interpolation directe"

print("Workflow invariants OK:", sorted(workflows.keys()))
PY

IMG="${VERIFY_DOCKER_IMAGE:-}"
if [ -n "$IMG" ]; then
  echo "=== 3. Smoke tests conteneur ($IMG) ==="
  cleanup() {
    docker rm -f smoke-dev smoke-clerk >/dev/null 2>&1 || true
  }
  trap cleanup EXIT

  # Sans dépôt : refus clair.
  if out=$(docker run --rm -e IDENTITY_PROVIDER=dev "$IMG" 2>&1); then
    echo "::error::l'image a démarré sans GITACL_REPO"; exit 1
  fi
  printf '%s\n' "$out" | grep -Eq 'GITACL_REPO.*est obligatoire' || { echo "$out"; exit 1; }

  wait_http() {
    local url="$1" code=000
    for _ in $(seq 1 30); do
      code=$(curl -s -o /dev/null -w '%{http_code}' "$url" || true)
      [ "$code" != 000 ] && { echo "$code"; return 0; }
      sleep 1
    done
    echo "$code"
  }

  # Mode dev + GITHUB_REPO URL sans .git : /healthz=200, /ready=503 (amont volontairement down).
  docker run -d --name smoke-dev -p 127.0.0.1:19090:19090 \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITHUB_REPO=https://github.com/test/repo -e PORT=19090 \
    -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
  hz=$(wait_http http://127.0.0.1:19090/healthz)
  rd=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19090/ready || true)
  [ "$hz" = 200 ] || { docker logs smoke-dev; echo "smoke-dev /healthz=$hz"; exit 1; }
  [ "$rd" = 503 ] || { docker logs smoke-dev; echo "smoke-dev /ready=$rd"; exit 1; }
  docker rm -f smoke-dev >/dev/null

  # Profil Clerk Railway (OIDC_ORG_ID, sans ORG_DOMAIN ni OIDC_AUDIENCES) : /healthz=200, /ready=503,
  # découverte 200.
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
