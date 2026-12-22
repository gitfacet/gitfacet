#!/usr/bin/env bash
# Regression checks for the direct CI -> live delivery pipeline and distributable packaging.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
cd "$ROOT"
if [ "${VERIFY_IMAGE_ONLY:-0}" = 1 ]; then
  IMG=${VERIFY_DOCKER_IMAGE:-}
  [ -z "$IMG" ] && exit 0
  if [ -n "${VERIFY_EXPECTED_ARCH:-}" ]; then
    test "$(docker image inspect --format '{{.Architecture}}' "$IMG")" = "$VERIFY_EXPECTED_ARCH"
  fi
  if out=$(docker run --rm -e IDENTITY_PROVIDER=dev "$IMG" 2>&1); then
    echo "image started without GITACL_REPO" >&2
    exit 1
  fi
  grep -Eq 'GITACL_REPO.*(is required|est obligatoire)' <<<"$out"
  exit 0
fi
sh -n dist/entrypoint.sh dist/assemble.sh
if command -v shellcheck >/dev/null 2>&1; then shellcheck -s sh dist/entrypoint.sh dist/assemble.sh; fi
if command -v actionlint >/dev/null 2>&1; then actionlint .github/workflows/*.yml; fi
python3 -m unittest discover -s scripts/ai-review/tests -p 'test_review.py'
WF_SCRIPTS=$(mktemp -d "${TMPDIR:-/tmp}/verify-workflows.XXXXXX")
trap 'rm -rf "$WF_SCRIPTS"' EXIT
export WF_SCRIPTS
python3 - <<'PY'
import glob, json, pathlib, re, subprocess
def parse_yaml(path):
 try:
  import yaml
  return yaml.safe_load(pathlib.Path(path).read_text())
 except ImportError:
  out=subprocess.check_output(["ruby","-ryaml","-rjson","-e","puts JSON.generate(YAML.load_file(ARGV[0]))",path],text=True)
  return json.loads(out)
root=pathlib.Path('.')
paths=glob.glob('.github/workflows/*.yml')
wfs={pathlib.Path(p).name: parse_yaml(p) for p in paths}
assert not pathlib.Path('.github/workflows/cd-dist.yml').exists()
assert not pathlib.Path('.github/workflows/cd-demo.yml').exists()
assert not list(pathlib.Path('dist/release').glob('*')) if pathlib.Path('dist/release').exists() else True
for p,w in wfs.items():
 text=pathlib.Path('.github/workflows',p).read_text()
 assert 'CLERK_SECRET_KEY' not in text and 'NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY' not in text, f'{p}: legacy identity secret'
 for m in re.finditer(r'npm\s+(?:install|i)\b([^\n]*)', text):
  args=m.group(1)
  if re.search(r'(^|\s)(-g|--global)(\s|$)', args):
   pkgs=[a for a in args.split() if not a.startswith('-')]
   assert pkgs and all(re.search(r'.@\d', x) for x in pkgs), f'{p}: unpinned global npm install'
 for job in (w.get('jobs') or {}).values():
  for step in (job.get('steps') or []):
   u=str(step.get('uses') or '')
   if u and not u.startswith(('./','docker://')): assert re.fullmatch(r'[^@\s]+@[0-9a-f]{40}',u),f'{p}: unpinned {u}'
   if u.startswith('actions/checkout'): assert (step.get('with') or {}).get('persist-credentials') is False, f'{p}: checkout credentials'
   if u.startswith('actions/download-artifact') and 'run-id' in (step.get('with') or {}): assert (w.get('permissions') or {}).get('actions') == 'read', f'{p}: download-artifact permissions'
   if u.startswith('docker/build-push-action'): assert (step.get('with') or {}).get('push') is False, f'{p}: Docker push'
 on=w.get('on',w.get(True,{})) or {}
 if 'workflow_run' in on:
  assert 'contents: write' not in text, f'{p}: workflow_run workflow writes Git'
for pub in ('cd-public-pr.yml','cd-public-verify.yml'):
 assert set((wfs[pub].get('on',wfs[pub].get(True,{})) or {})) == {'workflow_dispatch'}, f'{pub}: publication trigger'
ci=wfs['ci.yml']; public=wfs['cd-public-pr.yml']
ci_env=ci.get('env') or {}; public_env=public.get('env') or {}
pins=dict(line.split('=',1) for line in pathlib.Path('dist/versions.env').read_text().splitlines()
          if line.strip() and not line.lstrip().startswith('#'))
for dockerfile in ('dist/Dockerfile','dist/Dockerfile.saas'):
 args=dict(re.findall(r'^ARG ([A-Z_]+)=(\S*)$', pathlib.Path(dockerfile).read_text(), re.M))
 for key,value in pins.items():
  assert args.get(key)==value, f'{dockerfile}: ARG {key}={args.get(key)} but dist/versions.env has {value}'
for key in ('TRIVY_SHA256','TRIVY_SHA256_ARM64','ACTIONLINT_SHA256','ACTIONLINT_SHA256_ARM64'):
 assert re.fullmatch(r'[0-9a-f]{64}',str(ci_env.get(key,''))) and ci_env.get(key)==public_env.get(key), f'{key}: scanner checksum parity'
for key in ('TRIVY_VERSION','ACTIONLINT_VERSION','ZIZMOR_VERSION'):
 assert ci_env.get(key)==public_env.get(key), f'{key}: scanner version parity'
for jid,job in (ci.get('jobs') or {}).items():
 assert job.get('continue-on-error') in (None,False), f'ci:{jid}: continue-on-error'
 for step in job.get('steps') or []: assert step.get('continue-on-error') in (None,False), f'ci:{jid}: step continue-on-error'
review=ci['jobs'].get('ai-review',{})
key_steps=[st for st in review.get('steps',[]) if 'secrets.OPENROUTER_API_KEY' in json.dumps(st)]
assert len(key_steps)==1 and key_steps[0].get('id')=='ai-review-start', 'OPENROUTER_API_KEY scope'
assert ci['jobs']['ci'].get('runs-on') == "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}", 'ci runner routing'
assert public['jobs']['prepare'].get('runs-on') == "${{ vars.GITFACET_CI_HEAVY_RUNNER || vars.GITFACET_CI_RUNNER || 'ubuntu-latest' }}", 'public runner routing'
live=wfs['cd-e2e-live.yml']; trig=live.get('on',live.get(True,{}))
assert trig['workflow_run']['workflows']==['ci'] and trig['workflow_run']['types']==['completed'] and trig['workflow_run']['branches']==['main']
assert live.get('permissions')=={'actions':'read','contents':'read'}
assert set(live['jobs'])=={'scope','live'}
for jid in live['jobs']:
 c=' '.join(str(live['jobs'][jid].get('if','')).split())
 for x in ("github.event.workflow_run.event == 'push'","github.event.workflow_run.head_branch == 'main'","github.event.workflow_run.head_repository.full_name == github.repository"):
  assert x in c, f'live:{jid}: missing {x}'
steps=live['jobs']['live']['steps']; names=[str(s.get('name','')) for s in steps]
runs='\n'.join(str(s.get('run','')) for s in steps)
assert names.index('Require the live E2E token') < names.index('Assemble distributable directory')
assert names.index('Assemble distributable directory') < names.index('Validate compose configuration') < names.index('Build live image')
assert runs.index('run-endurance.sh') < runs.index('run-cd-live-github.sh') < runs.index('--reset-only')
reset=next(s for s in steps if s.get('name','').startswith('Reset'))
assert reset.get('if')=='always()'
marker=[s for s in steps if 'marker' in s.get('name','').lower()]
assert len(marker)==2 and all(s.get('if')=='success()' for s in marker)
assert max(names.index(s['name']) for s in marker) > names.index('Reset test repository and release lock')
assert 'cache-to' in json.dumps(steps) and 'scope=git-acl-dist' in json.dumps(steps)
assert 'contents: write' not in pathlib.Path('.github/workflows/cd-e2e-live.yml').read_text()
# Extract the decision script for executable smoke tests, as CI does.
scope=next(s for s in live['jobs']['scope']['steps'] if s.get('id')=='scope')['run']
path=pathlib.Path(__import__('os').environ['WF_SCRIPTS'])/'cd-e2e-live-scope.sh'; path.write_text(scope); path.chmod(0o755)
print('workflow invariants: OK')
PY
# Scope executable probes. The dispatch path is independent of GitHub API and must ship.
out=$(EVENT_NAME=workflow_dispatch REPO=o/r TESTED_SHA=$(printf '%040d' 1) GITHUB_OUTPUT=/dev/stdout bash "$WF_SCRIPTS/cd-e2e-live-scope.sh")
grep -qx 'ship=true' <<<"$out"
# A missing marker fails closed, proving scope never silently skips a commit.
mkdir -p "$WF_SCRIPTS/bin"
cat >"$WF_SCRIPTS/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -eu
case "$*" in
 *actions/workflows/cd-e2e-live.yml/runs*) echo '{"workflow_runs":[]}' ;;
 *actions/artifacts*) echo '{"artifacts":[]}' ;;
 *) exit 1 ;;
esac
STUB
chmod +x "$WF_SCRIPTS/bin/gh"
set +e
missing=$(PATH="$WF_SCRIPTS/bin:$PATH" EVENT_NAME=workflow_run REPO=o/r TESTED_SHA=$(printf '%040d' 1) GITHUB_OUTPUT=/dev/stdout GH_TOKEN=x bash "$WF_SCRIPTS/cd-e2e-live-scope.sh" 2>&1)
rc=$?
set -e
test "$rc" = 0 && grep -q 'ship=true' <<<"$missing"
echo "scope executable checks: dispatch, missing marker fail-closed"
