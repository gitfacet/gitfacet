#!/usr/bin/env bash
# Contrôles de non-régression CI/CD & packaging dist/ :
# 1. Syntaxe shell + shellcheck de dist/entrypoint.sh et dist/assemble.sh.
# 2. Invariants YAML des workflows GitHub Actions :
#    - tout download-artifact avec run-id impose permissions.actions == read (bug cd-railway)
#    - cd-dist.yml impose permissions.contents == write et include-hidden-files: true
#    - aucune construction Docker ne pousse vers un registre public (push: true interdit)
#    - ci.yml installe rust-toolchain dans e2e-core et e2e-oidc-cli
# 3. Si VERIFY_DOCKER_IMAGE est défini : smoke tests conteneur (sans GITACL_REPO, GITHUB_REPO
#    en URL sans .git, et profil Clerk Railway sans ORG_DOMAIN ni OIDC_AUDIENCES).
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

for name, wf in workflows.items():
    perms = wf.get("permissions") or {}
    for job_id, job in (wf.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            uses = str(step.get("uses") or "")
            w = step.get("with") or {}
            if uses.startswith("actions/download-artifact") and "run-id" in w:
                assert perms.get("actions") == "read", (
                    f"{name}:{job_id}: download-artifact avec run-id exige permissions.actions == read"
                )
            if uses.startswith("docker/build-push-action"):
                assert w.get("push") is False, f"{name}:{job_id}: push Docker doit rester false"

# cd-dist : écriture sur main + fichiers cachés (.dockerignore) conservés dans l'artefact.
cd_dist = workflows["cd-dist.yml"]
assert (cd_dist.get("permissions") or {}).get("contents") == "write"
pkg_steps = cd_dist["jobs"]["package"]["steps"]
up_steps = [s for s in pkg_steps if str(s.get("uses") or "").startswith("actions/upload-artifact")]
assert up_steps and (up_steps[0].get("with") or {}).get("include-hidden-files") is True

# ci.yml : e2e-core et e2e-oidc-cli installent dtolnay/rust-toolchain.
ci_jobs = workflows["ci.yml"]["jobs"]
for job_id in ("e2e-core", "e2e-oidc-cli"):
    assert job_id in ci_jobs, f"job {job_id} absent de ci.yml"
    uses_list = [str(s.get("uses") or "") for s in ci_jobs[job_id]["steps"]]
    assert any(u.startswith("dtolnay/rust-toolchain") for u in uses_list), (
        f"ci.yml:{job_id} doit installer dtolnay/rust-toolchain"
    )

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
    -e IDENTITY_PROVIDER=dev -e GITHUB_REPO=https://github.com/test/repo -e PORT=19090 \
    -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
  hz=$(wait_http http://127.0.0.1:19090/healthz)
  rd=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19090/ready || true)
  [ "$hz" = 200 ] || { docker logs smoke-dev; echo "smoke-dev /healthz=$hz"; exit 1; }
  [ "$rd" = 503 ] || { docker logs smoke-dev; echo "smoke-dev /ready=$rd"; exit 1; }
  docker rm -f smoke-dev >/dev/null

  # Profil Clerk Railway (sans ORG_DOMAIN ni OIDC_AUDIENCES) : /healthz=200, /ready=503, découverte 200.
  docker run -d --name smoke-clerk -p 127.0.0.1:19091:19091 \
    -e IDENTITY_PROVIDER=oidc \
    -e OIDC_ISSUER=https://clerk.example.test \
    -e OIDC_CLI_CLIENT_ID=cli-test \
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
