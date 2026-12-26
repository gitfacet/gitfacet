#!/usr/bin/env bash
# shellcheck disable=SC2086 # $ALL is a list of task names, split on purpose
# Which CI tasks a change re-runs (turbo.json inputs), checked on a scratch copy of the working
# tree: each case edits files, asks Turborepo for the task hashes (dry run, nothing executed) and
# compares them with the unedited copy. A task whose hash changed runs again; any other task is
# answered from the cache of a previous run. The cases keep the guarantees of the change detection
# this replaced (pull request #52, findings 1 and 7 of its review):
#   - a tests/phase0 change re-runs the Rust suites (core, OIDC, multi-tenant), not only phase0;
#   - a change to ci.yml, the task definitions, deny.toml or .trivyignore re-runs everything.
# Usage: tests/ci/verify-task-graph.sh   (needs the root `npm ci`: node_modules/.bin/turbo)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
TURBO="$REPO_ROOT/node_modules/.bin/turbo"
[ -x "$TURBO" ] || { echo "verify-task-graph: run npm ci at the repository root first" >&2; exit 2; }
export TURBO_TELEMETRY_DISABLED=1 DO_NOT_TRACK=1 TURBO_NO_UPDATE_NOTIFIER=1

WORK="$(mktemp -d "${TMPDIR:-/tmp}/verify-task-graph.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
scratch="$WORK/repo"
mkdir -p "$scratch"
# Tracked and untracked (not ignored) files, as Turborepo hashes them.
(cd "$REPO_ROOT" && git ls-files -z --cached --others --exclude-standard | while IFS= read -r -d '' f; do
  [ -e "$f" ] && printf '%s\0' "$f"
done | tar --null -T - -cf -) | tar -xf - -C "$scratch"
ln -s "$REPO_ROOT/node_modules" "$scratch/node_modules"
g() { git -C "$scratch" -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false "$@"; }
g init -q -b main
g add -A
g commit -q -m base

ALL="$(bash "$REPO_ROOT/tests/ci/tasks.sh" list) sbom"
# hashes -> "task hash" lines, sorted.
hashes() {
  (cd "$scratch" && "$TURBO" run $ALL --dry=json 2>/dev/null) | python3 -c '
import json, sys
for t in json.load(sys.stdin)["tasks"]:
    print(t["taskId"].split("#")[-1], t["hash"])' | sort
}
base="$(hashes)"
[ "$(printf '%s\n' "$base" | wc -l | tr -d ' ')" -eq "$(printf '%s\n' $ALL | wc -l | tr -d ' ')" ] \
  || { echo "FAIL: turbo does not know every task:" >&2; printf '%s\n' "$base" >&2; exit 1; }
[ "$(hashes)" = "$base" ] || { echo "FAIL: task hashes are not stable" >&2; exit 1; }
echo "ok  stable hashes for $(printf '%s\n' "$base" | wc -l | tr -d ' ') tasks"

fails=0

# Files Git ignores (build output, dependencies, suite work directories, local secrets) are not
# task inputs: one probe per pattern of every .gitignore, each confirmed ignored by Git, changes no
# hash. Root patterns are probed in every top-level source directory.
probes=$(cd "$scratch" && python3 - <<'PY'
import pathlib, subprocess
files = subprocess.check_output(["git", "ls-files", "*.gitignore", ".gitignore"], text=True).split()
roots = ["formal", "server", "cli", "admin-cli", "runner", "deploy/runner", "web", "dist", "infra", "tests/e2e", "tests/phase0", "tests/idp", "scripts"]
out = set()
for f in files:
    base = str(pathlib.Path(f).parent)
    for line in pathlib.Path(f).read_text().splitlines():
        p = line.strip()
        if not p or p.startswith("#") or p.startswith("!"):
            continue
        anchored = p.startswith("/") or "/" in p.rstrip("/")
        p = p.strip("/")
        is_dir = line.rstrip().endswith("/") or ("*" not in p and "." not in p[1:])
        name = p.replace("*", "x")
        rel = f"{name}/verify-task-graph-probe" if is_dir else name
        dirs = [base] if (base != "." or anchored) else roots + ["."]
        for d in dirs:
            path = rel if d == "." else f"{d}/{rel}"
            if path.split("/")[0] == "node_modules":  # the scratch copy links the real one
                continue
            out.add(path)
print("\n".join(sorted(out)))
PY
)
# Usual names under web/.env* (web/.env.example, kept by Git, stays an input: case "web example").
probes="$probes web/.env.local web/.env.production.local"
for p in $probes; do
  mkdir -p "$scratch/$(dirname "$p")" && printf 'probe\n' >"$scratch/$p"
  g check-ignore -q -- "$p" || { echo "FAIL ignored files: probe $p is not ignored by Git" >&2; fails=$((fails + 1)); }
done
now="$(hashes)"
changed="$(join <(printf '%s\n' "$base") <(printf '%s\n' "$now") | awk '$2 != $3 {print $1}' | tr '\n' ' ')"
for p in $probes; do rm -f "$scratch/$p"; done
if [ -n "$changed" ]; then echo "FAIL ignored files change task hashes: $changed" >&2; fails=$((fails + 1))
else echo "ok  $(printf '%s\n' $probes | wc -l | tr -d ' ') files in Git-ignored places: no hash changes"; fi

# check LABEL "FILE..." "TASKS THAT MUST RE-RUN" ["TASKS THAT MUST NOT"|all]
check() {
  local label=$1 files=$2 must=$3 mustnot=${4:-} f now changed t
  for f in $files; do
    mkdir -p "$scratch/$(dirname "$f")"
    case "$f" in
      *.json) printf '\n' >>"$scratch/$f" ;; # still valid JSON
      *) printf '\n# verify-task-graph edit\n' >>"$scratch/$f" ;;
    esac
  done
  now="$(hashes)"
  changed="$(join <(printf '%s\n' "$base") <(printf '%s\n' "$now") | awk '$2 != $3 {print $1}' | tr '\n' ' ')"
  for f in $files; do
    if g ls-files --error-unmatch -- "$f" >/dev/null 2>&1; then g checkout -q -- "$f"; else rm -f "$scratch/$f"; fi
  done
  [ "$must" = all ] && must=$ALL
  for t in $must; do
    case " $changed " in *" $t "*) ;; *) echo "FAIL $label: $t must re-run (re-run: $changed)" >&2; fails=$((fails + 1)) ;; esac
  done
  for t in $mustnot; do
    case " $changed " in *" $t "*) echo "FAIL $label: $t must not re-run (re-run: $changed)" >&2; fails=$((fails + 1)) ;; esac
  done
  echo "ok  $label: re-runs $changed"
}

LOAD_TASKS="e2e-load-1 e2e-load-2 e2e-load-3"
RUST_TASKS="server-rust cli-rust rust-deps e2e-core e2e-oidc e2e-multitenant dist-checks e2e-security-1 e2e-security-2 $LOAD_TASKS"
check "tests/phase0/versions.env" tests/phase0/versions.env "e2e-phase0 $RUST_TASKS" "formal web idp public-export"
check "tests/phase0/upstream/" tests/phase0/upstream/Dockerfile "e2e-phase0 e2e-core e2e-oidc e2e-multitenant" "web idp"
check "Lean model" formal/lean/GitFacet/Model.lean "formal" "$RUST_TASKS web idp e2e-phase0"
check "Kani scripts (their shell tests)" formal/scripts/verify-kani.sh "formal workflow-lint" "$RUST_TASKS web idp e2e-phase0"
check "ACL conformance vectors" formal/vectors/acl_conformance.json "formal web" "$RUST_TASKS idp e2e-phase0"
check "ACL resolver" server/crates/acl/src/resolve.rs "formal $RUST_TASKS admin-cli-rust" "web idp e2e-phase0"
check "server source" server/crates/gateway/src/lib.rs "formal $RUST_TASKS image-scan sbom public-export public-sync" \
  "web idp e2e-phase0 workflow-lint admin-cli-rust runner-rust"
check "server crate outside the export" server/Cargo.lock "$RUST_TASKS image-scan sbom public-export" "web idp"
check "cli source" cli/src/main.rs "server-rust cli-rust admin-cli-rust e2e-core e2e-oidc e2e-security-1 e2e-security-2 $LOAD_TASKS public-export" "web idp runner-rust"
# Only the two top-level Rust READMEs are omitted. Packaging still ships the server README.
check "server README" server/README.md "dist-checks public-export public-sync" "server-rust cli-rust admin-cli-rust"
check "CLI README" cli/README.md "" "server-rust cli-rust admin-cli-rust"
# Keep the cross-suite checks and the helpers used by cli/tests/login_mock_idp.rs.
for f in tests/e2e/oidc/mock-idp.py tests/e2e/live/fake-browser.sh; do
  check "$f" "$f" "server-rust cli-rust" "admin-cli-rust"
done
# gfct-admin is built on the library of cli/, and its tests share the mock of cli/tests.
for f in cli/Cargo.lock cli/src/lib.rs cli/tests/control/mock.rs; do
  check "$f" "$f" "server-rust cli-rust admin-cli-rust"
done
all_but() {
  local t
  for t in $ALL; do case " $1 " in *" $t "*) ;; *) printf '%s ' "$t" ;; esac; done
}
# gfct-admin and the runner are standalone crates that nothing else uses: their own task and the
# dependency audit, nothing else.
for f in admin-cli/src/main.rs admin-cli/tests/admin_cli.rs admin-cli/Cargo.toml admin-cli/Cargo.lock; do
  check "$f" "$f" "admin-cli-rust rust-deps" "$(all_but "admin-cli-rust rust-deps")"
done
for f in runner/src/main.rs runner/tests/job.rs runner/Cargo.toml runner/Cargo.lock; do
  check "$f" "$f" "runner-rust rust-deps" "$(all_but "runner-rust rust-deps")"
done
check "runner image" deploy/runner/Dockerfile "runner-rust workflow-lint" "$(all_but "runner-rust workflow-lint")"
# runner/tests/job.rs reads the signature example of the protocol page.
check "runner protocol page" docs/self-hosted-runners.md "runner-rust" "$(all_but runner-rust)"
check "dist/Dockerfile" dist/Dockerfile "dist-checks e2e-security-1 e2e-security-2 $LOAD_TASKS image-scan sbom public-export workflow-lint" \
  "web idp e2e-phase0"
check "SaaS image" dist/Dockerfile.saas "e2e-multitenant dist-checks workflow-lint" "web idp"
check "load suite" tests/e2e/load/cases.sh "$LOAD_TASKS server-rust workflow-lint" "web idp e2e-phase0 image-scan"
check "web" web/package.json "formal web sbom" "$RUST_TASKS admin-cli-rust runner-rust e2e-phase0 idp workflow-lint"
# The web tests run the managed runner's entrypoint (web/lib/ci-fly-e2e.test.ts).
for f in ci-runner/entrypoint.sh ci-runner/Dockerfile; do
  check "$f" "$f" "web" "$RUST_TASKS admin-cli-rust runner-rust e2e-phase0 idp workflow-lint"
done
# Name rule shared by the gateway and the web app (issue #187): the web tests read these vectors.
check "shared person-id vectors" server/crates/core/src/person_id_vectors.json "formal server-rust web" "idp e2e-phase0 workflow-lint"
# Gateway default file/push size limits are checked against the public docs and agent skill.
check "shared gateway default limits" server/crates/gateway/src/config.rs "formal server-rust web" "idp e2e-phase0 workflow-lint"
check "web example environment" web/.env.example "formal web" "$RUST_TASKS e2e-phase0 idp workflow-lint"
check "test identity provider" tests/idp/run.sh "idp" "$RUST_TASKS web e2e-phase0"
check "infra" infra/README.md "workflow-lint" "$RUST_TASKS web idp"
check "another workflow" .github/workflows/load.yml "workflow-lint" "$RUST_TASKS web idp"
check "AI reviewer (its unit tests)" scripts/ai-review/review.py "workflow-lint" "$RUST_TASKS web idp"
check "load campaign tooling (its unit tests)" tests/facet-engine/bench.py "workflow-lint" "$RUST_TASKS web idp"
check "engine maintenance thresholds read by the load tooling" server/crates/facet-engine/src/lib.rs \
  "formal $RUST_TASKS workflow-lint" "web idp e2e-phase0"
check "runner release workflow" .github/workflows/release-runner.yml "workflow-lint" "$RUST_TASKS admin-cli-rust runner-rust web idp"
check "docs only" docs/README.md "" "$ALL"
for f in .github/workflows/ci.yml turbo.json package.json package-lock.json tests/ci/tasks.sh deny.toml .trivyignore; do
  check "$f" "$f" all
done
runner_hashes="$(CI_HEAVY_RUNNER="${CI_HEAVY_RUNNER:-ubuntu-latest}-alt" hashes)"
runner_changed="$(join <(printf '%s\n' "$base") <(printf '%s\n' "$runner_hashes") | awk '$2 != $3 {print $1}' | tr '\n' ' ')"
for t in $ALL; do
  case " $runner_changed " in *" $t "*) ;; *) echo "FAIL CI_HEAVY_RUNNER change: $t must re-run (re-run: $runner_changed)" >&2; fails=$((fails + 1)) ;; esac
done
echo "ok  CI_HEAVY_RUNNER change: re-runs all $(printf '%s\n' $ALL | wc -l | tr -d ' ') tasks"

# The local worktree graph has narrower inputs than CI. Exercise the real hashes
# without compiling Rust or opening a shared compiler cache in this test.
(
  cd "$scratch"
  rust_hashes() {
    "$TURBO" run acl-unit acl-integration gitacl-core --root-turbo-json=tests/ci/turbo-rust.json --dry=json |
      jq -er '
        if ([.tasks[] | select(.resolvedTaskDefinition.cache == false) | .taskId] != ["gitacl-core"])
        then error("only Core must always run") else
        .tasks[] | select(.taskId != "gitacl-core") | [.taskId, .hash] | @tsv end' | sort
  }
  export GITFACET_TEST_RUSTC=compiler-a
  before=$(rust_hashes)
  expect_changes() {
    local changed
    changed=$(join <(echo "$before") <(echo "$1") | awk '$2 != $3 {print $1}' | paste -sd ' ' -)
    [ "$changed" = "$2" ] || { echo "FAIL local Rust: $3 changed [$changed], expected [$2]" >&2; exit 1; }
  }
  check_acl() {
    local file=$1 expected=$2 after
    printf '\n' >>"$file"
    after=$(rust_hashes)
    git checkout -q -- "$file"
    expect_changes "$after" "$expected" "$file"
  }
  both="acl-integration acl-unit"
  check_acl server/crates/core/src/person_id_vectors.json ""
  check_acl server/crates/acl/tests/fixtures/demo/.permissions.fixture acl-integration
  check_acl server/crates/acl/tests/compile.rs acl-integration
  check_acl server/crates/acl/src/resolve.rs "$both"
  check_acl server/crates/acl/Cargo.toml "$both"
  check_acl server/Cargo.lock "$both"
  after=$(GITFACET_TEST_RUSTC=compiler-b rust_hashes)
  expect_changes "$after" "$both" compiler
  after=$(RUSTFLAGS='-C debug-assertions=yes' rust_hashes)
  expect_changes "$after" "$both" RUSTFLAGS
  echo "ok  local Rust: ACL unit, integration, Core and toolchain boundaries"

  # Test the entry point with real Turbo and stubbed Rust tools. No server or
  # compiler is required on workflow-lint runners.
  mkdir "$WORK/bin" "$WORK/home" .git/gitfacet-rust-tests
  printf '#!/bin/sh\necho "sccache 0.21.0"\n' >"$WORK/bin/sccache"
  printf '#!/bin/sh\necho "test compiler"\n' >"$WORK/bin/rustc"
  cat >"$WORK/bin/cargo" <<'STUB'
#!/usr/bin/env bash
set -eu
root=$(pwd -P)
[[ $CARGO_TARGET_DIR == "$root/server/target" && $CARGO_BUILD_BUILD_DIR == "$CARGO_TARGET_DIR" ]]
if [[ -n ${RUSTFLAGS:-} ]]; then
  [[ -z ${CARGO_ENCODED_RUSTFLAGS+x}${SCCACHE_BASEDIRS+x} ]]
else
  [[ $SCCACHE_BASEDIRS == "$root" && $CARGO_ENCODED_RUSTFLAGS == "--remap-path-prefix=$root=." ]]
  [[ $SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS == *CARGO_MANIFEST_DIR* ]]
fi
echo "$*" >>"$HOME/cargo-runs"
STUB
  chmod +x "$WORK/bin/"*
  local_rust() {
    env -i HOME="$WORK/home" PATH="$WORK/bin:$PATH" TURBO_TELEMETRY_DISABLED=1 \
      CARGO_TARGET_DIR="$WORK/shared" CARGO_BUILD_BUILD_DIR="$WORK/shared" "$@"
  }
  touch -t 200001010000 .git/gitfacet-rust-tests/{stale-meta.json,keep.txt}
  local_rust bash scripts/test-rust-worktree.sh --force >/dev/null
  [[ ! -e .git/gitfacet-rust-tests/stale-meta.json && -e .git/gitfacet-rust-tests/keep.txt ]]
  local_rust bash scripts/test-rust-worktree.sh >/dev/null
  [[ $(wc -l <"$WORK/home/cargo-runs") -eq 4 ]]
  local_rust RUSTFLAGS='-C debug-assertions=yes' bash scripts/cargo-worktree.sh test
  echo "ok  local Rust: forced refresh, cache reuse, cleanup and isolated build directories"
)

# Lockfiles: a package with an install script fails the check, by lockfile and name (CI installs
# with --ignore-scripts). Checked on each lockfile of a scratch copy.
for lf in package-lock.json web/package-lock.json tests/idp/package-lock.json; do
  lock="$WORK/lock"
  rm -rf "$lock" && mkdir -p "$lock/web" "$lock/tests/idp"
  for f in package-lock.json web/package-lock.json tests/idp/package-lock.json; do cp "$scratch/$f" "$lock/$f"; done
  jq '.packages["node_modules/verify-probe"] = {"version": "1.0.0", "hasInstallScript": true}' "$scratch/$lf" >"$lock/$lf"
  if out=$(bash "$REPO_ROOT/tests/ci/tasks.sh" install-scripts "$lock" 2>&1); then
    echo "FAIL install scripts: not detected in $lf" >&2; fails=$((fails + 1))
  elif ! grep -qF "$lf: node_modules/verify-probe" <<<"$out"; then
    echo "FAIL install scripts: $lf not named in: $out" >&2; fails=$((fails + 1))
  else echo "ok  install script in $lf: fails, named"; fi
done
if bash "$REPO_ROOT/tests/ci/tasks.sh" install-scripts "$scratch" >/dev/null; then echo "ok  lockfiles: no install script"
else echo "FAIL lockfiles: install script found" >&2; fails=$((fails + 1)); fi

[ "$fails" -eq 0 ] || { echo "verify-task-graph: $fails failure(s)" >&2; exit 1; }
echo "verify-task-graph: OK"
