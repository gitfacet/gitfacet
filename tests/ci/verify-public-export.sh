#!/usr/bin/env bash
# Exit gate for the open-source export (dist/assemble-public.sh) targeting the public repository
# gitfacet/gitfacet-server. Fails on the first discrepancy.
#
# Usage: tests/ci/verify-public-export.sh <EXPORT_DIR>
#
# 1. Static audit of workflows destined for the public repo (dist/public-repo/.github/workflows):
#    no privileged triggers, no secrets or environments in ci.yml, publishing confined to the
#    `publish` job of publish.yml, pinned actions, token not persisted by checkout.
# 2. Nothing private in the export: no paths, package names, symbols, secret names, or tokens.
# 3. PUBLIC_MANIFEST.json consistent with the tree, Cargo workspace narrowed to the nine open
#    crates, dependency policy identical to this repository.
# 4. server/ and cli/ in the export: cargo fmt, clippy, tests (--locked).
# 5. Image built from the export: startup, user 2001, /healthz.
# 6. trivy: config, source secrets, image vulnerabilities and secrets.
#
# Optional variables:
#   PUBLIC_EXPORT_IMAGE       image already built from EXPORT_DIR (otherwise `docker build`)
#   VERIFY_PUBLIC_TARGET_DIR  cargo build target directory outside the export
#   TRIVY_VERSION             aquasec/trivy image version used if `trivy` is not installed
#
# Compatible with bash 3.2 (macOS).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: $0 <EXPORT_DIR>" >&2
  exit 2
fi
EXPORT_DIR="$(cd "$1" && pwd)"
PUBLIC_WORKFLOWS="$REPO_ROOT/dist/public-repo/.github/workflows"
ASSEMBLE="$REPO_ROOT/dist/assemble-public.sh"

fail() {
  echo "verify-public-export: FAIL: $*" >&2
  exit 1
}

WORK="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-verify-public.XXXXXX")"
SMOKE_NAME="gitfacet-public-smoke-$$"
TRIVY_NAME="gitfacet-public-trivy-$$"
cleanup() {
  docker rm -f "$SMOKE_NAME" "$TRIVY_NAME" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

echo "=== 1. Public repository workflows (static audit) ==="
[ -f "$PUBLIC_WORKFLOWS/ci.yml" ] || fail "dist/public-repo/.github/workflows/ci.yml missing"
[ -f "$PUBLIC_WORKFLOWS/publish.yml" ] || fail "dist/public-repo/.github/workflows/publish.yml missing"
# No Dockerfile under dist/public-repo: the public repo's Dockerfile comes from dist/Dockerfile.
if [ -n "$(find "$REPO_ROOT/dist/public-repo" -iname 'Dockerfile*' -print)" ]; then
  fail "Dockerfile forbidden under dist/public-repo (the public image comes from dist/Dockerfile)"
fi

python3 - "$PUBLIC_WORKFLOWS" "$WORK" <<'PY'
import glob, json, pathlib, re, subprocess, sys

root, work = sys.argv[1], sys.argv[2]

def parse_yaml(path):
    try:
        import yaml  # type: ignore
        with open(path, encoding="utf-8") as f:
            wf = yaml.safe_load(f)
    except ImportError:
        out = subprocess.check_output(
            ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path],
            text=True,
        )
        wf = json.loads(out)
    # YAML 1.1 parses the `on` key as boolean true (True in Python, "true" via ruby/JSON).
    for alias in (True, "true"):
        if alias in wf:
            wf["on"] = wf.pop(alias)
    return wf

def die(msg):
    sys.exit(f"verify-public-export: FAIL: {msg}")

def triggers(wf):
    on = wf.get("on")
    if isinstance(on, str):
        return {on: None}
    if isinstance(on, list):
        return {k: None for k in on}
    return dict(on or {})

def dump(obj):
    # Text of everything GitHub executes or evaluates (YAML comments are excluded).
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, default=str)

def env_name(job):
    env = job.get("environment")
    return env.get("name") if isinstance(env, dict) else env

SHA = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40}$")
FORBIDDEN_TRIGGERS = ("pull_request_target", "workflow_run")

files = sorted(glob.glob(f"{root}/*.yml") + glob.glob(f"{root}/*.yaml"))
workflows = {pathlib.Path(p).name: parse_yaml(p) for p in files}
if set(workflows) != {"ci.yml", "publish.yml"}:
    die(f"expected public workflows: ci.yml and publish.yml, found: {sorted(workflows)}")

for name, wf in workflows.items():
    text = dump(wf)
    trig = triggers(wf)
    for bad in FORBIDDEN_TRIGGERS:
        if bad in trig or bad in text:
            die(f"{name}: '{bad}' forbidden (privileged trigger)")
    if wf.get("permissions") != {}:
        die(f"{name}: `permissions: {{}}` required at workflow level")
    for job_id, job in (wf.get("jobs") or {}).items():
        if "permissions" not in job:
            die(f"{name}:{job_id}: job permissions must be explicitly declared")
        if job.get("uses"):
            die(f"{name}:{job_id}: reusable workflow forbidden")
        if job.get("continue-on-error") not in (None, False):
            die(f"{name}:{job_id}: continue-on-error forbidden")
        if "self-hosted" in dump(job.get("runs-on")):
            die(f"{name}:{job_id}: self-hosted runner forbidden")
        for step in job.get("steps") or []:
            uses = str(step.get("uses") or "")
            w = step.get("with") or {}
            if step.get("continue-on-error") not in (None, False):
                die(f"{name}:{job_id}: step has continue-on-error")
            if uses and not SHA.match(uses):
                die(f"{name}:{job_id}: action not pinned by 40-char SHA: {uses}")
            if uses.startswith("actions/checkout@") and w.get("persist-credentials") is not False:
                die(f"{name}:{job_id}: actions/checkout missing persist-credentials: false")

# --- ci.yml: runs on unreviewed code, holds nothing. ---
ci = workflows["ci.yml"]
trig = triggers(ci)
if set(trig) != {"pull_request", "push"}:
    die(f"ci.yml: expected triggers pull_request and push, found {sorted(trig)}")
if (trig.get("push") or {}).get("branches") != ["main"]:
    die("ci.yml: push restricted to branch main")
ci_text = dump(ci)
if "secrets." in ci_text or "secrets[" in ci_text:
    die("ci.yml: no reference to `secrets.` is allowed")
for needle in ("github.token", "GITHUB_TOKEN", "id-token"):
    if needle in ci_text:
        die(f"ci.yml: '{needle}' forbidden")
for job_id in ("manifest", "server", "cli", "security-rust", "security-config", "docker-build-and-scan"):
    if job_id not in ci["jobs"]:
        die(f"ci.yml: job {job_id} missing")
for job_id, job in ci["jobs"].items():
    if "environment" in job:
        die(f"ci.yml:{job_id}: `environment:` forbidden")
    if job.get("permissions") not in ({}, {"contents": "read"}):
        die(f"ci.yml:{job_id}: permissions restricted to contents: read")
    for step in job.get("steps") or []:
        if str(step.get("uses") or "").startswith("docker/build-push-action@"):
            if (step.get("with") or {}).get("push") is not False:
                die(f"ci.yml:{job_id}: Docker build must keep push: false")
ci_runs = " ".join(str(s.get("run") or "") for j in ci["jobs"].values() for s in j.get("steps") or [])
for needle in ("cargo fmt --check", "cargo clippy --all-targets --locked -- -D warnings", "cargo test --locked",
               "cargo audit", "cargo deny", "trivy config", "trivy fs --scanners secret",
               "trivy image --exit-code 1", "actionlint", "zizmor --offline"):
    if needle not in ci_runs:
        die(f"ci.yml: check '{needle}' missing")

# --- publish.yml: holds write permissions, never runs on a PR. ---
pub = workflows["publish.yml"]
trig = triggers(pub)
if set(trig) != {"push", "workflow_dispatch"}:
    die(f"publish.yml: expected triggers push and workflow_dispatch, found {sorted(trig)}")
push = trig.get("push") or {}
if push.get("branches") != ["main"] or push.get("tags") != ["v*.*.*"]:
    die("publish.yml: push restricted to branches [main] and tags ['v*.*.*']")
if set(push) - {"branches", "tags"}:
    die("publish.yml: unexpected push filter")
if "pull_request" in dump(pub):
    die("publish.yml: 'pull_request' forbidden")
jobs = pub["jobs"]
if list(jobs) != ["verify", "publish", "verify-published"]:
    die(f"publish.yml: expected jobs verify, publish, verify-published; found {list(jobs)}")
GUARDS = ("github.repository == 'gitfacet/gitfacet-server' &&", "github.ref == 'refs/heads/main'",
          "startsWith(github.ref, 'refs/tags/v')")
for job_id, job in jobs.items():
    cond = " ".join(str(job.get("if") or "").split())
    for g in GUARDS:
        if g not in cond:
            die(f"publish.yml:{job_id}: guard '{g}' missing from job condition")
    if "||" in cond.replace("github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/v')", ""):
        die(f"publish.yml:{job_id}: job condition widens the main / v-tag guard")
    secrets_used = set(re.findall(r"secrets\.([A-Za-z0-9_]+)", dump(job)))
    if "secrets[" in dump(job) or "toJSON(secrets" in dump(job).replace(" ", ""):
        die(f"publish.yml:{job_id}: indirect access to secrets forbidden")
    if job_id == "publish":
        if secrets_used != {"DOCKERHUB_TOKEN"}:
            die(f"publish.yml:publish: only secrets.DOCKERHUB_TOKEN is allowed, found {sorted(secrets_used)}")
    else:
        if secrets_used:
            die(f"publish.yml:{job_id}: no secrets allowed, found {sorted(secrets_used)}")
        if "environment" in job:
            die(f"publish.yml:{job_id}: `environment:` reserved for the publish job")
        if "github.token" in dump(job) or "GITHUB_TOKEN" in dump(job):
            die(f"publish.yml:{job_id}: workflow token forbidden outside the publish job")

verify, publish, published = jobs["verify"], jobs["publish"], jobs["verify-published"]
if verify.get("permissions") != {"contents": "read"}:
    die("publish.yml:verify: expected permissions contents: read")
if "needs" in verify:
    die("publish.yml:verify: must not depend on any job")
verify_runs = " ".join(str(s.get("run") or "") for s in verify.get("steps") or [])
for needle in ("cargo fmt --check", "cargo clippy --all-targets --locked -- -D warnings", "cargo test --locked",
               "trivy config", "trivy fs --scanners secret", "zizmor --offline", "merge-base --is-ancestor"):
    if needle not in verify_runs:
        die(f"publish.yml:verify: check '{needle}' missing")

if publish.get("needs") not in ("verify", ["verify"]):
    die("publish.yml:publish: needs: [verify] required")
if env_name(publish) != "release":
    die("publish.yml:publish: environment: release required")
if publish.get("permissions") != {"contents": "read", "packages": "write", "id-token": "write", "attestations": "write"}:
    die("publish.yml:publish: expected permissions contents: read, packages: write, id-token: write, attestations: write")
pub_uses = [str(s.get("uses") or "") for s in publish.get("steps") or []]
if not any(u.startswith("actions/attest-build-provenance@") for u in pub_uses):
    die("publish.yml:publish: actions/attest-build-provenance missing")
builds = [s for s in publish["steps"] if str(s.get("uses") or "").startswith("docker/build-push-action@")]
if len(builds) != 1:
    die("publish.yml:publish: expected exactly one docker/build-push-action step")
bw = builds[0].get("with") or {}
if bw.get("push") is not True:
    die("publish.yml:publish: expected push: true")
platforms = {p.strip() for p in str(bw.get("platforms") or "").split(",")}
if platforms != {"linux/amd64", "linux/arm64"}:
    die("publish.yml:publish: expected platforms linux/amd64,linux/arm64")
if "cache-from" in bw or "cache-to" in bw or bw.get("no-cache") is not True:
    die("publish.yml:publish: cacheless published build required (no-cache: true, neither cache-from nor cache-to)")
if any("cache" in u.split("@")[0].lower() for u in pub_uses):
    die("publish.yml:publish: no cache action allowed in publish job")
logins = [s for s in publish["steps"] if str(s.get("uses") or "").startswith("docker/login-action@")]
if len(logins) != 2:
    die("publish.yml:publish: expected two logins (GHCR, Docker Hub)")
for s in logins:
    w = s.get("with") or {}
    if w.get("logout") is not True:
        die("publish.yml:publish: docker/login-action missing logout: true")
    if "secrets.DOCKERHUB_TOKEN" in str(w.get("password")) and not s.get("if"):
        die("publish.yml:publish: Docker Hub login must be conditional")
labels = dump(publish)
for needle in ("org.opencontainers.image.revision", "org.opencontainers.image.source", "ghcr.io"):
    if needle not in labels:
        die(f"publish.yml:publish: '{needle}' missing")

if published.get("needs") not in ("publish", ["publish"]):
    die("publish.yml:verify-published: needs: [publish] required")
if published.get("permissions") != {}:
    die("publish.yml:verify-published: permissions: {} required")
pub_runs = " ".join(str(s.get("run") or "") for s in published.get("steps") or [])
for needle in ("docker pull", "@$DIGEST", "2001", "/healthz", "docker.io/"):
    if needle not in pub_runs:
        die(f"publish.yml:verify-published: check '{needle}' missing")
if any(str(s.get("uses") or "").startswith("docker/login-action@") for s in published.get("steps") or []):
    die("publish.yml:verify-published: no registry login allowed (anonymous pull)")

# Manifest check: same step in ci.yml (manifest job) and publish.yml (verify job).
# Its script is extracted and replayed against the export (section 3): it must compute the same
# hash as dist/assemble-public.sh.
MANIFEST_STEP = "Manifest — tree hash"
def manifest_script(job, where):
    steps = [s for s in job.get("steps") or [] if s.get("name") == MANIFEST_STEP]
    if len(steps) != 1 or not steps[0].get("run"):
        die(f"{where}: step '{MANIFEST_STEP}' missing")
    if steps[0].get("if") is not None:
        die(f"{where}: step '{MANIFEST_STEP}' must not be conditional")
    return steps[0]["run"]
ci_manifest = manifest_script(ci["jobs"]["manifest"], "ci.yml:manifest")
if manifest_script(verify, "publish.yml:verify") != ci_manifest:
    die("manifest check differs between ci.yml and publish.yml")
pathlib.Path(work, "manifest-check.sh").write_text(ci_manifest, encoding="utf-8")

print("Public workflows compliant:", ", ".join(sorted(workflows)))
PY

if command -v actionlint >/dev/null 2>&1; then
  actionlint "$PUBLIC_WORKFLOWS"/*.yml
else
  echo "actionlint not installed: check skipped"
fi
if command -v zizmor >/dev/null 2>&1; then
  zizmor --offline "$PUBLIC_WORKFLOWS"
else
  echo "zizmor not installed: check skipped"
fi

echo "=== 2. Nothing private in the export ==="
for forbidden in \
  .github .git web infra docs openspec dist admin-cli \
  server/crates/saas server/modules/tenant-saas \
  server/target cli/target
do
  [ ! -e "$EXPORT_DIR/$forbidden" ] || fail "forbidden path in export: $forbidden"
done
stray=$(find "$EXPORT_DIR" \( -name '*.local.env' -o -name '.env' -o -name '.env.*' -o -name 'hosts.json' \
  -o -name '*.tfstate' -o -name '*.tfvars' -o -name 'target' -o -name 'node_modules' \) -print)
[ -z "$stray" ] || fail "forbidden file or directory in export: $stray"
special=$(find "$EXPORT_DIR" ! -type f ! -type d -print)
[ -z "$special" ] || fail "symlink or special file in export: $special"
# Keys: only unit-test fixture keys at their known location.
pems=$(find "$EXPORT_DIR" -name '*.pem' ! -path "$EXPORT_DIR/server/modules/identity-oidc/tests/fixtures/*" -print)
[ -z "$pems" ] || fail "key outside test fixtures: $pems"
keys=$(find "$EXPORT_DIR" \( -name '*.key' -o -name '*.p12' -o -name '*.pfx' -o -name 'id_rsa*' -o -name 'id_ed25519*' \) -print)
[ -z "$keys" ] || fail "key file in export: $keys"

# Forbidden content patterns (extended regular expressions). Tokens are matched by their actual
# shape (prefix + length), not prefix alone.
scan_forbidden() {
  local label="$1" pattern="$2" hits files count rc
  scan_sequence=$((scan_sequence + 1))
  hits="$WORK/forbidden-$scan_sequence"
  rc=0
  grep -rnE -- "$pattern" "$EXPORT_DIR" >"$hits" 2>/dev/null || rc=$?
  [ "$rc" -le 1 ] || fail "forbidden content scan did not run ($label)"
  if [ -s "$hits" ]; then
    count=$(wc -l <"$hits" | tr -d ' ')
    files=$(cut -d: -f1 "$hits" | sort -u | sed "s#^$EXPORT_DIR/##" | paste -sd, -)
    printf 'verify-public-export: forbidden content label=%s matches=%s files=%s\n' \
      "$label" "$count" "$files" >&2
    fail "forbidden content in export ($label)"
  fi
}
scan_sequence=0
scan_forbidden "private module or crate" 'tenant[-_]saas|crates/saas|gitfacet[-_]saas'
scan_forbidden "internal admin CLI" 'admin-cli/|gfct-admin|gitfacet[-_]admin[-_]cli|/admin/(enrollments|workspaces|pending-users)'
scan_forbidden "private symbol" 'ControlPlaneResolver|ClerkSaasResolver'
scan_forbidden "private secret name" 'INTERNAL_API_SECRET|RAILWAY_API_TOKEN|GODADDY_API_TOKEN|CLOUDFLARE_API_TOKEN|CLERK_SECRET_KEY'
scan_forbidden "private infrastructure ID" 'glorious-leech|living-terrapin|0bd3c23c-5f19-401e-9671-801c378e8e30|8ebdb5e2be19808423dc54cfbbab8897|e98a61ae65bacdfce6af85289e7dd661|7db7c9fa-e010-41ec-963d-197660d48757|9009c53b-a6b1-4127-bd7f-24f7bd3f6a22|992cff42-b031-475d-b64e-2f5978b6030b|3aaa4c54-492a-445b-b1ff-e7d0cb9bcda3'
scan_forbidden "private Railway hostname" '[A-Za-z0-9.-]+\.up\.railway\.app'
scan_forbidden "private repo or account" '(^|[^[:alnum:]_-])(asauvage|ovrsea|eltonio450|etdej)([^[:alnum:]_-]|$)|git-acl-cd-e2e|gitfacet/gitfacet([^a-zA-Z0-9_-]|$)'
scan_sequence=$((scan_sequence + 1))
hits="$WORK/forbidden-$scan_sequence"
python3 - "$EXPORT_DIR" >"$hits" <<'PY'
import pathlib, re, sys

root = pathlib.Path(sys.argv[1])
pattern = re.compile(r"(^|[^A-Za-z0-9_.-])(web|infra|openspec)/|docs/(security|design)/|\.github")
# The push policy and the symbolic link tests legitimately name customer GitHub workflow paths.
policy_rel = {
    "server/crates/acl/src/push_policy.rs",
    "server/crates/acl/src/symlink.rs",
    "server/crates/facet-engine/tests/symlink_tests.rs",
}
policy_literal = re.compile(r"\.github/(workflows|\.permissions|README\.md)\b")

for path in sorted(root.rglob("*")):
    if not path.is_file():
        continue
    rel = path.relative_to(root).as_posix()
    text = path.read_text(encoding="utf-8", errors="ignore")
    for lineno, line in enumerate(text.splitlines(), 1):
        candidate = policy_literal.sub("", line) if rel in policy_rel else line
        if pattern.search(candidate):
            print(f"{path}:{lineno}:{line}")
PY
if [ -s "$hits" ]; then
  count=$(wc -l <"$hits" | tr -d ' ')
  files=$(cut -d: -f1 "$hits" | sort -u | sed "s#^$EXPORT_DIR/##" | paste -sd, -)
  printf 'verify-public-export: forbidden content label=reference to private directory matches=%s files=%s\n' \
    "$count" "$files" >&2
  fail "forbidden content in export (reference to private directory)"
fi
scan_forbidden "GitHub token" 'gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}'
scan_forbidden "secret key sk_test_ / sk_live_" 'sk_(test|live)_[A-Za-z0-9]{8,}'
scan_forbidden "publishable key pk_test_ / pk_live_" 'pk_(test|live)_[A-Za-z0-9]{8,}'
scan_forbidden "Clerk application or instance ID" 'app_3[A-Za-z0-9]{15,}|ins_3[A-Za-z0-9]{15,}'
scan_forbidden "JWT" 'eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}'
echo "No private paths, crates, symbols, secrets, or tokens in export"
[ ! -e "$EXPORT_DIR/server/crates/gateway/src/telemetry_enabled.rs" ] || fail "enabled telemetry source leaked into public export"
if grep -RIilE 'opentelemetry|OTEL_EXPORTER' "$EXPORT_DIR" >/dev/null; then
  fail "OpenTelemetry dependency, source, or OTLP configuration leaked into public export"
fi

echo "=== 3. Manifest, Cargo workspace, dependency policy ==="
[ -f "$EXPORT_DIR/PUBLIC_MANIFEST.json" ] || fail "PUBLIC_MANIFEST.json missing"
tree_before=$("$ASSEMBLE" --tree-hash "$EXPORT_DIR")
python3 - "$EXPORT_DIR" "$tree_before" "$REPO_ROOT" <<'PY'
import json, pathlib, re, sys

export, tree, repo_root = pathlib.Path(sys.argv[1]), sys.argv[2], pathlib.Path(sys.argv[3])

def die(msg):
    sys.exit(f"verify-public-export: FAIL: {msg}")

m = json.loads((export / "PUBLIC_MANIFEST.json").read_text(encoding="utf-8"))
if set(m) != {"schema_version", "repository", "source_commit", "oss_tree_sha256", "versions"}:
    die(f"PUBLIC_MANIFEST.json: unexpected fields {sorted(m)}")
if m["schema_version"] != 1:
    die("PUBLIC_MANIFEST.json: schema_version must be 1")
if m["repository"] != "gitfacet/gitfacet-server":
    die("PUBLIC_MANIFEST.json: repository must be gitfacet/gitfacet-server")
if not re.fullmatch(r"[0-9a-f]{40}|unknown", m["source_commit"]):
    die("PUBLIC_MANIFEST.json: source_commit must be a commit hash")
if m["oss_tree_sha256"] != tree:
    die(f"PUBLIC_MANIFEST.json: oss_tree_sha256 does not match tree (computed {tree})")
versions = {}
for line in (export / "versions.env").read_text(encoding="utf-8").splitlines():
    line = line.strip()
    if line and not line.startswith("#"):
        k, _, v = line.partition("=")
        versions[k] = v
if m["versions"] != versions or not versions:
    die("PUBLIC_MANIFEST.json: versions differ from versions.env")

expected = {
    "crates/acl", "crates/core", "crates/gateway",
    "modules/identity-dev", "modules/identity-oidc", "modules/tenant-single",
    "modules/upstream-github", "modules/upstream-local-git", "crates/facet-engine",
}
cargo = (export / "server/Cargo.toml").read_text(encoding="utf-8")
mm = re.search(r"(?m)^members = \[(.*)\]$", cargo)
members = set(re.findall(r'"([^"]+)"', mm.group(1))) if mm else set()
if members != expected:
    die(f"server/Cargo.toml: unexpected members {sorted(members ^ expected)}")
present = {str(p.parent.relative_to(export / "server")) for p in (export / "server").glob("*/*/Cargo.toml")}
if present != expected:
    die(f"server/: crates present differ from open-source list {sorted(present ^ expected)}")
lock = (export / "server/Cargo.lock").read_text(encoding="utf-8")
local = set(re.findall(r'(?m)^\[\[package\]\]\nname = "([^"]+)"\nversion = "[^"]+"\n(?!source = )', lock))
names = set()
for member in expected:
    t = (export / "server" / member / "Cargo.toml").read_text(encoding="utf-8")
    names.add(re.search(r'(?ms)^\[package\]\s.*?^name\s*=\s*"([^"]+)"', t).group(1))
if local != names:
    die(f"server/Cargo.lock: unexpected local packages {sorted(local ^ names)}")

def rules(path):
    return [l.strip() for l in path.read_text(encoding="utf-8").splitlines() if l.strip() and not l.strip().startswith("#")]
if rules(export / "deny.toml") != rules(repo_root / "deny.toml"):
    die("export deny.toml: rules differ from root deny.toml (update dist/public-repo/deny.toml)")

lic = (export / "LICENSE").read_text(encoding="utf-8")
if "MIT License" not in lic or "GitFacet contributors" not in lic:
    die("LICENSE: expected MIT license for 'GitFacet contributors'")
print("Manifest consistent, oss_tree_sha256 =", tree)
PY
# The manifest check from the public workflows accepts this export (identical hash computation).
(cd "$EXPORT_DIR" && bash "$WORK/manifest-check.sh") || fail "public workflow manifest check rejected the export"
[ -x "$EXPORT_DIR/entrypoint.sh" ] || fail "entrypoint.sh must be executable"
sh -n "$EXPORT_DIR/entrypoint.sh"
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -s sh "$EXPORT_DIR/entrypoint.sh"
fi

echo "=== 4. Rust: export server/ and cli/ (fmt, clippy, tests, --locked) ==="
TARGET_ROOT="${VERIFY_PUBLIC_TARGET_DIR:-${TMPDIR:-/tmp}/gitfacet-public-verify-target}"
for crate_dir in server cli; do
  echo "--- $crate_dir"
  (
    cd "$EXPORT_DIR/$crate_dir"
    export CARGO_TARGET_DIR="$TARGET_ROOT/$crate_dir"
    cargo fmt --check
    cargo clippy --all-targets --all-features --locked -- -D warnings
    cargo test --all-features --locked
  )
done

echo "=== 5. Image built from export: startup, user 2001, /healthz ==="
if docker compose version >/dev/null 2>&1; then
  docker compose -f "$EXPORT_DIR/docker-compose.yml" config -q
  docker compose -f "$EXPORT_DIR/docker-compose.yml" --profile compose config -q
else
  echo "docker compose not installed: skipping docker-compose.yml validation"
fi
IMG="${PUBLIC_EXPORT_IMAGE:-}"
if [ -z "$IMG" ]; then
  IMG=gitfacet-server-public:verify
  docker build -t "$IMG" "$EXPORT_DIR"
fi
if out=$(docker run --rm -e IDENTITY_PROVIDER=dev "$IMG" 2>&1); then
  fail "image started without a configured repository"
fi
printf '%s\n' "$out" | grep -Eq 'GITACL_REPO.*(is required|est obligatoire)' || { echo "$out"; fail "missing-repo rejection: unexpected message"; }
user=$(docker inspect --format '{{.Config.User}}' "$IMG")
[ "$user" = "2001:2001" ] || fail "image user: '$user' (expected 2001:2001)"
docker run -d --name "$SMOKE_NAME" -p 127.0.0.1::19090 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITHUB_REPO=https://github.com/test/repo -e PORT=19090 \
  -e GITACL_UPSTREAM_URL=http://127.0.0.1:1 "$IMG" >/dev/null
host_port=$(docker port "$SMOKE_NAME" 19090/tcp | head -1 | sed 's/.*://')
code=000
for _ in $(seq 1 30); do
  code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:${host_port}/healthz" || true)
  [ "$code" = 200 ] && break
  sleep 1
done
uid=$(docker exec "$SMOKE_NAME" id -u || true)
if [ "$code" != 200 ] || [ "$uid" != 2001 ]; then
  docker logs "$SMOKE_NAME" >&2 || true
  fail "startup: /healthz=$code, UID=$uid (expected 200 and 2001)"
fi
docker rm -f "$SMOKE_NAME" >/dev/null
echo "Image $IMG: missing-repo rejection, user 2001:2001, UID 2001, /healthz=200"

echo "=== 6. trivy: config, source secrets, image ==="
TRIVY_DOCKER_IMAGE="aquasec/trivy:${TRIVY_VERSION:-0.76.2}"
# If trivy is installed, run it directly. Otherwise use the official image, copying the export into
# the container (docker cp), which also works when Docker cannot see host directories.
# In arguments, @ROOT@ refers to the export directory.
run_trivy() {
  local args=() a
  if command -v trivy >/dev/null 2>&1; then
    for a in "$@"; do args+=("${a//@ROOT@/$EXPORT_DIR}"); done
    trivy "${args[@]}"
    return
  fi
  for a in "$@"; do args+=("${a//@ROOT@//src}"); done
  docker rm -f "$TRIVY_NAME" >/dev/null 2>&1 || true
  docker create --name "$TRIVY_NAME" -v gitfacet-trivy-cache:/root/.cache "$TRIVY_DOCKER_IMAGE" "${args[@]}" >/dev/null
  docker cp -q "$EXPORT_DIR/." "$TRIVY_NAME:/src"
  if [ -f "$WORK/image.tar" ]; then
    docker cp -q "$WORK/image.tar" "$TRIVY_NAME:/image.tar"
  fi
  local rc=0
  docker start -a "$TRIVY_NAME" || rc=$?
  docker rm -f "$TRIVY_NAME" >/dev/null 2>&1 || true
  return "$rc"
}
run_trivy config --exit-code 1 --severity HIGH,CRITICAL @ROOT@
run_trivy fs --scanners secret --exit-code 1 @ROOT@
if command -v trivy >/dev/null 2>&1; then
  image_ref=("$IMG")
else
  docker save "$IMG" -o "$WORK/image.tar"
  image_ref=(--input /image.tar)
fi
run_trivy image --exit-code 1 --severity HIGH,CRITICAL --ignore-unfixed --ignorefile @ROOT@/.trivyignore "${image_ref[@]}"
run_trivy image --scanners secret --exit-code 1 "${image_ref[@]}"

# Checks must not have written anything into the export.
tree_after=$("$ASSEMBLE" --tree-hash "$EXPORT_DIR")
[ "$tree_before" = "$tree_after" ] || fail "export was modified during checks"
[ ! -e "$EXPORT_DIR/server/target" ] && [ ! -e "$EXPORT_DIR/cli/target" ] || fail "target directory created in export"

echo "verify-public-export: OK ($EXPORT_DIR, oss_tree_sha256=$tree_after)"
