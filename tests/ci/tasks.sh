#!/usr/bin/env bash
# CI tasks, one function per task. Turborepo (turbo.json, root package.json) decides which tasks
# run, in parallel and only when their inputs changed; this file only says what each task does and
# which tools it needs. See docs/ci.md.
#
# Usage: tests/ci/tasks.sh run <task>       run one task (what `turbo run <task>` calls)
#        tests/ci/tasks.sh needs <task>...  tools the tasks need: rust, node, lean, scanners, buildx
#        tests/ci/tasks.sh list             every task of a full run
#
# Every task starts at once, whatever the number of cores: most suites spend their time waiting
# (containers, network, polling), and each has its own Docker project, working directory and
# random host ports. CPU-heavy work (Rust compilation, image builds) goes through `compute`: one
# at a time, with all cores, in critical-path order, each result built once and shared. Other
# shared resources (the distributable image, the trivy database) are taken under a lock.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
cd "$REPO_ROOT"
OUT="$REPO_ROOT/.ci-out"
mkdir -p "$OUT/locks"

# Every task of a full run (pull request); `sbom` is added on pushes to main.
TASKS="formal server-rust cli-rust rust-deps e2e-phase0 e2e-core e2e-oidc e2e-multitenant dist-checks
e2e-security-1 e2e-security-2 e2e-load-1 e2e-load-2 e2e-load-3 image-scan public-export public-sync workflow-lint web idp"

# Commands the tasks expect on the machine (GitHub's ubuntu-latest has them all). The workflow
# installs the rest itself (Node, Rust, Lean, cargo tools, Trivy, actionlint, zizmor, buildx); `prereqs`
# fails the job at its start, naming what is missing, on a machine without them.
PREREQS="bash git docker curl python3 perl openssl jq tar gzip zstd pgrep bc sha256sum base64 nc timeout
shellcheck awk sed find pipx sudo flock"

# Tasks that call an outside service (an automated reviewer, for instance) rather than check the
# code: never cached (`"cache": false` in turbo.json, nothing else may set it). Empty for now; see
# docs/ci.md, "Adding a task that calls an outside service".
UNCACHED_TASKS=""

# Tasks whose output leaves CI (uploaded as a release artifact, published or deployed): on a push to
# main they always run there, never answered from the cache imported from the merged pull request
# (ci.yml, Plan step).
PUBLISHED_TASKS="sbom"

# Lockfiles installed by CI (`npm ci --ignore-scripts` everywhere): a package that declares an
# install script fails the run by name (`install-scripts`), so that one is never added unnoticed.
LOCKFILES="package-lock.json web/package-lock.json tests/idp/package-lock.json"

# Tasks whose failure is reported (warning, step summary) without failing the run: a space-separated
# list, set in ci.yml (CI_NONBLOCKING_TASKS). Honoured only for UNCACHED_TASKS: a test suite's
# failure always fails the run.
NONBLOCKING_TASKS="${CI_NONBLOCKING_TASKS:-}"

# --- Helpers -------------------------------------------------------------------------------------

file_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

# locked <name> <command...>: runs the command while holding a lock shared by every task.
locked() {
  local name=$1
  shift
  if command -v flock >/dev/null 2>&1; then
    # Lock held on a file descriptor of a subshell, so the command may be a shell function. The
    # command runs without that descriptor: a process it leaves behind (a test's orphaned child)
    # would otherwise keep the lock until it exits, and stall every later step that takes it.
    (
      flock 9
      "$@" 9>&-
    ) 9>"$OUT/locks/$name.lock"
  else # macOS without flock: directory lock.
    until mkdir "$OUT/locks/$name.d" 2>/dev/null; do sleep 1; done
    local rc=0
    "$@" || rc=$?
    rmdir "$OUT/locks/$name.d"
    return "$rc"
  fi
}

# compute <priority> <command...>: CPU-heavy step. Runs alone among compute steps (waiting suites
# keep running), lowest priority number first among those waiting:
#   1 host gateway and CLI (core, OIDC, security)   2 distributable image (security, load)
#   3 SaaS image (multi-tenant)                      4 clippy and test builds
#   5 public export (image, Rust checks)             6 web build
compute() {
  local prio=$1 q="$OUT/compute-queue" me first
  shift
  mkdir -p "$q"
  local t0
  t0=$(perl -MTime::HiRes=time -e 'printf "%.6f", time')
  me="$prio-$t0-$$-$RANDOM"
  : >"$q/$me"
  # Order: wait until this entry is the first of the queue. Entries of a task that died (cancelled
  # run, local interrupt) are dropped.
  while :; do
    first=$(find "$q" -type f -exec basename {} \; 2>/dev/null | sort | head -n 1)
    [ "$first" = "$me" ] && break
    if ! kill -0 "$(printf '%s' "$first" | cut -d- -f3)" 2>/dev/null; then
      rm -f "$q/$first"
      continue
    fi
    sleep 1
  done
  # Mutual exclusion: the shared lock (flock, released by the kernel if its holder dies). The entry
  # leaves the queue once the lock is held, so the next one waits for the lock in turn.
  locked compute compute_run "$prio" "$t0" "$q/$me" "$@"
}
# compute_run <priority> <queued at> <queue entry> <command...>: compute's step, under the lock.
compute_run() {
  local prio=$1 t0=$2 entry=$3 rc=0 t1 t2
  shift 3
  rm -f "$entry"
  t1=$(perl -MTime::HiRes=time -e 'printf "%.6f", time')
  echo "compute[$prio] start: $*"
  "$@" || rc=$?
  t2=$(perl -MTime::HiRes=time -e 'printf "%.6f", time')
  printf '%s\t%.0f\t%.0f\t%s\t%s\n' "$prio" "$(perl -e "print $t1 - $t0")" "$(perl -e "print $t2 - $t1")" "$rc" "$*" >>"$OUT/compute.tsv"
  echo "compute[$prio] done ($rc) in $(perl -e "printf '%.0f', $t2 - $t1") s: $*"
  return "$rc"
}

# Host gateway and CLI, debug profile, shared through server/target and cli/target.
host_binaries_unlocked() {
  local marker="$OUT/host-binaries.${CI_IMAGE_STAMP:-run}"
  if [ -f "$marker" ]; then
    echo "host binaries already built in this run"
    return 0
  fi
  compute 1 cargo build -q --locked --manifest-path server/Cargo.toml -p git-acl-gateway
  compute 1 cargo build -q --locked --manifest-path cli/Cargo.toml
  : >"$marker"
}
host_binaries() { locked host-binaries host_binaries_unlocked; }

# The trivy database is shared: one trivy process at a time (the function runs the binary).
trivy() { locked trivy "$(type -P trivy)" "$@"; }

# build_image <tag> <context> <cache scope> <priority>: docker build once per CI run (other tasks wait on the
# lock, then reuse it). Layer cache in the GitHub Actions cache when the runtime exposes it.
# docker_build <priority> <cache scope> <docker build arguments...>: in the compute queue; in CI,
# with BuildKit's layer cache kept in the GitHub Actions cache (an unchanged Rust build is reused).
docker_arch_suffix() {
  case "$(uname -m)" in
    x86_64|amd64) ;;
    aarch64|arm64) printf -- '-arm64' ;;
    *) echo "::error::unsupported architecture: $(uname -m)" >&2; return 1 ;;
  esac
}
docker_build() {
  local prio=$1 scope=$2
  shift 2
  if [ -n "${GITFACET_BUILDKIT_ADDR:-}" ] && docker buildx version >/dev/null 2>&1; then
    compute "$prio" docker buildx build --load --progress plain "$@"
    return
  fi
  if [ -n "${ACTIONS_RUNTIME_TOKEN:-}" ] && docker buildx version >/dev/null 2>&1; then
    local arch_suffix scoped
    arch_suffix=$(docker_arch_suffix)
    scoped="${scope}${arch_suffix}"
    local cache_args=(--cache-from "type=gha,scope=$scoped")
    local extra_scope
    while IFS= read -r extra_scope; do
      [ -n "$extra_scope" ] && cache_args+=(--cache-from "type=gha,scope=${extra_scope}${arch_suffix}")
    done < <(docker_cache_from_scopes)
    if [ "${CI_BUILDKIT_CACHE_WRITE:-0}" = 1 ]; then
      cache_args+=(--cache-to "type=gha,mode=max,ignore-error=true,scope=$scoped")
    fi
    compute "$prio" docker buildx build --load --progress plain "${cache_args[@]}" "$@"
  else
    compute "$prio" docker build "$@"
  fi
}

docker_cache_from_scopes() {
  local extra_scopes="${CI_BUILDKIT_CACHE_FROM_SCOPES:-}" extra_scope
  local -a _extra_scopes=()
  if [ -n "$extra_scopes" ]; then
    IFS=',' read -ra _extra_scopes <<<"$extra_scopes"
  fi
  for extra_scope in "${_extra_scopes[@]}"; do
    printf '%s\n' "$extra_scope"
  done
}

build_image() {
  locked "image-$1" build_image_unlocked "$@"
}
build_image_unlocked() {
  local tag=$1 ctx=$2 scope=$3 prio=$4 stamp="${CI_IMAGE_STAMP:-}"
  shift 4
  if [ -n "$stamp" ] && [ -f "$OUT/image-$tag.$stamp" ] && docker image inspect "$tag" >/dev/null 2>&1; then
    echo "image $tag already built in this run"
    return 0
  fi
  echo "Building image $tag from $ctx"
  docker_build "$prio" "$scope" "$@" -t "$tag" -f "$ctx/Dockerfile" "$ctx"
  if [ -n "$stamp" ]; then : >"$OUT/image-$tag.$stamp"; fi
}

# Distributable image (dist/assemble.sh output), shared by dist-checks, e2e-security-1,
# e2e-security-2, e2e-load-1, e2e-load-2, e2e-load-3, image-scan and sbom.
DIST_IMAGE=git-acl-dist:ci
dist_image() {
  locked "image-$DIST_IMAGE" dist_image_unlocked
}
dist_image_unlocked() {
  local stamp="${CI_IMAGE_STAMP:-}"
  if [ -n "$stamp" ] && [ -f "$OUT/image-$DIST_IMAGE.$stamp" ] && docker image inspect "$DIST_IMAGE" >/dev/null 2>&1; then
    return 0
  fi
  rm -rf "$OUT/dist"
  ./dist/assemble.sh "$OUT/dist"
  build_image_unlocked "$DIST_IMAGE" "$OUT/dist" git-acl-dist 2
}

group() { echo "::group::$*"; }
endgroup() { echo "::endgroup::"; }

# --- Tasks ---------------------------------------------------------------------------------------

# Rust: formatting, linting, tests, dependencies.
task_server-rust() {
  cd server
  cargo fmt --check
  compute 4 cargo clippy --all-targets --locked -- -D warnings
  compute 4 cargo clippy --all-targets --features telemetry --locked -- -D warnings
  compute 4 cargo test --locked --no-run
  cargo test --locked
  compute 4 cargo test --features telemetry --locked --no-run
  cargo test --features telemetry --locked
}
task_cli-rust() {
  cd cli
  cargo fmt --check
  compute 4 cargo test --locked --no-run
  cargo test --locked
}
task_rust-deps() {
  local ignores=() id d audit_log audit_rc try
  while IFS= read -r id; do
    ignores+=(--ignore "$id")
  done < <(grep -o 'id = "RUSTSEC-[0-9]*-[0-9]*"' deny.toml | grep -o 'RUSTSEC-[0-9-]*')
  group "cargo audit server"
  audit_log="$OUT/cargo-audit-server.log"
  audit_rc=0
  for try in 1 2 3; do
    audit_rc=0
    (cd server && cargo audit --deny warnings "${ignores[@]}") 2>&1 | tee "$audit_log" || audit_rc=$?
    if [ "$audit_rc" -eq 0 ] || [ "$try" -eq 3 ] || ! grep -Fq "couldn't fetch advisory database" "$audit_log"; then
      break
    fi
    echo "cargo audit fetch failed (attempt $try/3), retrying in 3s..." >&2
    sleep 3
  done
  rm -f "$audit_log"
  [ "$audit_rc" -eq 0 ] || return "$audit_rc"
  endgroup
  group "cargo audit cli"
  (cd cli && cargo audit --no-fetch --deny warnings "${ignores[@]}")
  endgroup
  for d in server cli; do
    cargo deny --manifest-path "$d/Cargo.toml" --config deny.toml check advisories bans licenses sources
  done
}

# End-to-end suites (each with its own Docker project and working directory). The host gateway and
# CLI are built once (host_binaries); the suites' own `cargo build` is then a no-op.
task_e2e-phase0() { tests/phase0/run.sh; }
task_e2e-core() {
  host_binaries
  : "${E2E_CORE_JOBS:=$([ "${GITFACET_LOCAL_CACHE:-0}" = 1 ] && echo 4 || echo 2)}"
  # The workers' logs stay in .ci-out/e2e-core on the runner (not uploaded): the run's own log only
  # shows the end of a failed worker's.
  rm -rf "$OUT/e2e-core"
  E2E_CORE_JOBS="$E2E_CORE_JOBS" E2E_CORE_LOG_DIR="$OUT/e2e-core" GITACL_E2E_PROJECT=gitacl-core \
    bash tests/e2e/run-core.sh
}
task_e2e-oidc() {
  host_binaries
  GITACL_E2E_PROJECT=gitacl-oidc-e2e bash tests/e2e/run-oidc-e2e.sh
}
# SaaS image (dist/Dockerfile.saas, identity-dev feature), the same build the suite would run
# itself: removed afterward.
task_e2e-multitenant() {
  local multitenant_img="gitfacet-saas:e2e-${CI_IMAGE_STAMP:-local}"
  # shellcheck disable=SC2329 # invoked by the EXIT trap
  cleanup_multitenant_image() {
    docker image rm -f "gitfacet-saas:e2e-${CI_IMAGE_STAMP:-local}" >/dev/null 2>&1 || true
  }
  trap cleanup_multitenant_image EXIT
  trap 'exit 143' INT TERM HUP
  docker_build 3 gitfacet-saas-e2e -f dist/Dockerfile.saas --build-arg CARGO_FEATURES=identity-dev \
    --label gitfacet.ci.transient=1 -t "$multitenant_img" .
  MULTITENANT_IMAGE="$multitenant_img" bash tests/e2e/run-multitenant-e2e.sh
}

# Distributable image: packaging checks, then the suites that run on it.
task_dist-checks() {
  sh -n dist/entrypoint.sh dist/assemble.sh
  shellcheck -s sh dist/entrypoint.sh dist/assemble.sh
  rm -rf "$OUT/dist-standalone"
  ./dist/assemble.sh "$OUT/dist-standalone"
  grep -qx 'landing_route=true' "$OUT/dist-standalone/DIST_MANIFEST.txt"
  docker compose -f dist/docker-compose.yml config -q
  docker compose -f dist/docker-compose.yml --profile compose config -q
  docker compose -f "$OUT/dist-standalone/docker-compose.yml" config -q
  docker compose -f "$OUT/dist-standalone/docker-compose.yml" --profile compose config -q
  dist_image
  # Container smoke tests only: the static checks of this script run in workflow-lint.
  VERIFY_IMAGE_ONLY=1 VERIFY_DOCKER_IMAGE=git-acl-dist:ci bash tests/ci/verify-dist-and-workflows.sh
}
task_e2e-security-1() {
  host_binaries
  dist_image
  SECURITY_IMAGE=git-acl-dist:ci SECURITY_WORK="$REPO_ROOT/tests/e2e/.work/security-1" GITACL_E2E_PROJECT=gitacl-security-1 bash tests/e2e/run-security.sh --part 1
}
task_e2e-security-2() {
  host_binaries
  dist_image
  SECURITY_IMAGE=git-acl-dist:ci SECURITY_WORK="$REPO_ROOT/tests/e2e/.work/security-2" GITACL_E2E_PROJECT=gitacl-security-2 bash tests/e2e/run-security.sh --part 2
}
# Load and robustness (quick profile): scenarios A1-I1 reproduce the defects of the Dec 11, 2026
# stress test and are strict expected failures (tests/e2e/load/known-failures.tsv); the large
# profile runs in load.yml (manual).
task_e2e-load-1() {
  dist_image
  GITACL_LOAD_PROJECT=gitacl-load-1 LOAD_WORK="$REPO_ROOT/tests/e2e/.work/load-1" LOAD_IMAGE=git-acl-dist:ci bash tests/e2e/run-load.sh J1 D1 A1 B1 C1 E4
}
task_e2e-load-2() {
  dist_image
  GITACL_LOAD_PROJECT=gitacl-load-2 LOAD_WORK="$REPO_ROOT/tests/e2e/.work/load-2" LOAD_IMAGE=git-acl-dist:ci bash tests/e2e/run-load.sh Q2 H1 R-RIGHTS E1 E2 E5
}
task_e2e-load-3() {
  dist_image
  GITACL_LOAD_PROJECT=gitacl-load-3 LOAD_WORK="$REPO_ROOT/tests/e2e/.work/load-3" LOAD_IMAGE=git-acl-dist:ci bash tests/e2e/run-load.sh F2 L1 Q1 E3 M1 R2 K1 V1 G1 N1 F1
}
# security-image: fixable vulnerabilities and secrets in the image.
task_image-scan() {
  dist_image
  trivy image --exit-code 1 --severity HIGH,CRITICAL --ignore-unfixed --ignorefile .trivyignore git-acl-dist:ci
  trivy image --scanners secret --exit-code 1 git-acl-dist:ci
}
# Shared web/ npm ci helper (caller must hold the web-npm lock and run inside web/).
web_npm_ci_unlocked() {
  local lock_sha stamp=node_modules/.gitfacet-lock-sha256
  lock_sha=$(file_sha256 package-lock.json)
  if [[ ! -d node_modules || ! -f $stamp || $(<"$stamp") != "$lock_sha" ]]; then
    npm ci --prefer-offline --ignore-scripts --no-fund --no-audit
    printf '%s\n' "$lock_sha" >"$stamp"
  fi
}

# Release the install lock before joining the compute queue. Other web tasks
# reuse the same lockfile stamp. Kani runs separately on a hosted runner.
task_formal() {
  (cd web && locked web-npm web_npm_ci_unlocked)
  SKIP_KANI=1 compute 4 bash formal/scripts/verify.sh
}

# CycloneDX inventories for the image, Rust crates and web app (pushes to main only).
# shellcheck disable=SC2329 # called indirectly via locked
web_sbom_unlocked() {
  (
    cd web
    web_npm_ci_unlocked
    npm sbom --sbom-format cyclonedx >"$1/sbom-web.cdx.json"
  )
}
task_sbom() {
  local d f sbom="$OUT/sbom"
  dist_image
  rm -rf "$sbom"
  mkdir -p "$sbom"
  trivy image --format cyclonedx --output "$sbom/sbom-image.cdx.json" git-acl-dist:ci
  for d in server cli; do
    (cd "$d" && cargo cyclonedx --format json --override-filename "sbom-$d.cdx")
    find "$d" -name "sbom-$d.cdx.json" -not -path '*/target/*' -exec mv {} "$sbom/" \;
  done
  locked web-npm web_sbom_unlocked "$sbom"
  for f in sbom-image sbom-server sbom-cli sbom-web; do
    test -s "$sbom/$f.cdx.json" || { echo "::error::$f.cdx.json missing or empty"; exit 1; }
  done
  ls -l "$sbom"
}

# Open-source export to the public repository (dist/public-repo/README.md): assembles and checks
# what cd-public-pr would propose, without publishing anything.
# When there is enough headroom, the export's own build directory starts as a copy of the main ones
# (server/target, cli/target, restored by the Rust cache and filled by server-rust and cli-rust):
# the dependencies are already compiled, only the export's crates are built. A copy, not the same
# directory: the export's binaries must not replace the ones the end-to-end suites run. The copy
# holds cargo's own build lock (target/debug/.cargo-lock, flock), so it never reads a directory that
# server-rust or cli-rust is writing; a copy taken before their build is only older, and cargo's
# fingerprints rebuild what changed. With low headroom, the export compiles into an empty target.
# compute runs it as `public_verify … || rc=$?`, where bash ignores `set -e`: the verification's
# status must be returned explicitly, or a failed check passes once the clean-up succeeds.
public_verify() (
  local exp=$1 tgt=$2 c rc=0 source_kb seeded_kb=0 available_kb du_ok=true
  # shellcheck disable=SC2329 # invoked by the EXIT trap
  cleanup_public_verify() {
    rm -rf "$tgt"
  }
  trap cleanup_public_verify EXIT
  trap 'exit 143' INT TERM HUP
  rm -rf "$tgt"
  mkdir -p "$tgt"
  for c in server cli; do
    if [ -d "$c/target/debug" ]; then
      if ! source_kb=$(du -sk "$c/target/debug" 2>/dev/null | awk 'NR == 1 {print $1}'); then
        du_ok=false
        break
      fi
      case "$source_kb" in
        ''|*[!0-9]*) du_ok=false; break ;;
      esac
      seeded_kb=$((seeded_kb + source_kb))
    fi
  done
  available_kb=$(df -Pk "$tgt" | awk 'NR == 2 {print $4}')
  case "$available_kb" in
    ''|*[!0-9]*) available_kb=0 ;;
  esac
  # Reserve 6 GiB beyond the copied debug tree to cover --all-features clippy/test output
  # while keeping >= 2 GiB free for gateway capacity checks.
  if [ "$du_ok" = true ] && [ "$seeded_kb" -gt 0 ] && [ "$available_kb" -ge $((seeded_kb + 6 * 1024 * 1024)) ]; then
    copy_args=(-a)
    if cp --help 2>&1 | grep -- '--reflink' >/dev/null; then
      copy_args=(-a --reflink=auto)
    fi
    copy_debug_tree() {
      local src=$1 dst=$2 entry base
      mkdir -p "$dst"
      for entry in "$src"/* "$src"/.[!.]* "$src"/..?*; do
        [ -e "$entry" ] || [ -L "$entry" ] || continue
        base=${entry##*/}
        [ "$base" = incremental ] && continue
        cp "${copy_args[@]}" "$entry" "$dst/"
      done
    }
    for c in server cli; do
      if [ -d "$c/target/debug" ]; then
        if command -v flock >/dev/null 2>&1; then
          (
            flock 9
            copy_debug_tree "$c/target/debug" "$tgt/$c/debug"
          ) 9>"$c/target/debug/.cargo-lock"
        else
          copy_debug_tree "$c/target/debug" "$tgt/$c/debug"
        fi
      fi
    done
    echo "export build directory seeded: $(du -sh "$tgt" | cut -f1), $(df -h "$tgt" | awk 'NR == 2 {print $4}') free"
  else
    echo "export build directory seed skipped: ${available_kb} KiB free, ${seeded_kb} KiB source, 6 GiB headroom required (du_ok=$du_ok)"
  fi
  PUBLIC_EXPORT_IMAGE="gitfacet-server-public:ci-${CI_IMAGE_STAMP:-local}" VERIFY_PUBLIC_TARGET_DIR="$tgt" \
    bash tests/ci/verify-public-export.sh "$exp" || rc=$?
  exit "$rc"
)

task_public-export() {
  local exp="$OUT/public-export" boot="$OUT/public-bootstrap" a b f
  local public_img="gitfacet-server-public:ci-${CI_IMAGE_STAMP:-local}"
  # shellcheck disable=SC2329 # invoked by the EXIT trap
  cleanup_public_export() {
    rm -rf "$OUT/public-export" "$OUT/public-bootstrap"
    docker image rm -f "gitfacet-server-public:ci-${CI_IMAGE_STAMP:-local}" >/dev/null 2>&1 || true
  }
  trap cleanup_public_export EXIT
  trap 'exit 143' INT TERM HUP
  sh -n dist/assemble-public.sh
  shellcheck -s sh dist/assemble-public.sh
  shellcheck tests/ci/verify-public-export.sh tests/ci/verify-public-sync.sh tests/ci/test-public-sync.sh
  rm -rf "$exp" "$boot"
  ./dist/assemble-public.sh "$exp"
  build_image "$public_img" "$exp" gitfacet-server-public 5 --label gitfacet.ci.transient=1
  # Mostly Rust compilation of the export (fmt, clippy, tests in a separate target directory).
  compute 5 public_verify "$exp" "${RUNNER_TEMP:-$OUT}/public-verify-target"
  # Governance files (initial commit of the public repository).
  ./dist/assemble-public.sh --with-governance "$boot"
  for f in .github/workflows/ci.yml .github/workflows/publish.yml .github/CODEOWNERS .github/dependabot.yml; do
    test -s "$boot/$f" || { echo "::error::$f missing from bootstrap export"; exit 1; }
  done
  # Governance files must not change the open-source tree hash.
  a=$(./dist/assemble-public.sh --tree-hash "$exp")
  b=$(./dist/assemble-public.sh --tree-hash "$boot")
  test "$a" = "$b" || { echo "::error::tree hashes differ with and without governance files"; exit 1; }
}
# Public sync, hermetic tests (local mock servers).
task_public-sync() { bash tests/ci/test-public-sync.sh; }

# Configuration: trivy config, actionlint, zizmor, workflow invariants, task graph.
task_workflow-lint() {
  trivy config --exit-code 1 --severity HIGH,CRITICAL --ignorefile .trivyignore.yaml dist/
  if [ -d infra ]; then trivy config --exit-code 1 --severity HIGH,CRITICAL infra/; fi
  actionlint
  zizmor --offline .github/workflows
  bash tests/ci/verify-dist-and-workflows.sh
  bash tests/ci/verify-task-graph.sh
}

# Web application (web/) and test identity provider (tests/idp/).
# shellcheck disable=SC2329 # called indirectly via locked
task_web_unlocked() {
  cd web
  # No dependency install scripts (none is needed: the lock file marks no package with one).
  web_npm_ci_unlocked
  npm audit --omit=dev --audit-level=high
  npm audit signatures
  compute 6 npx --no-install tsc --noEmit
  npm run lint --if-present
  npm test --if-present
  # Production build without any variable, as in web/Dockerfile: a page that needs the database or a
  # secret while Next.js prerenders fails here, not in the deployment's image build.
  NEXT_TELEMETRY_DISABLED=1 compute 6 npm run build
}
task_web() { locked web-npm task_web_unlocked; }
task_idp() {
  (cd tests/idp && npm ci --prefer-offline --ignore-scripts --no-fund --no-audit && npm audit --omit=dev --audit-level=high && npm audit signatures)
  tests/idp/run.sh
}

# --- Tools each task needs (the workflow installs only what the tasks to run need) ---------------
needs() {
  case "$1" in
    server-rust | cli-rust | e2e-core | e2e-oidc) echo rust ;;
    formal) echo rust node lean ;;
    rust-deps) echo rust cargo-tools ;;
    e2e-phase0 | e2e-multitenant | public-sync) echo docker ;;
    dist-checks) echo rust buildx scanners ;;
    e2e-security-1 | e2e-security-2 | e2e-load-1 | e2e-load-2 | e2e-load-3) echo rust buildx ;;
    image-scan) echo buildx scanners ;;
    sbom) echo rust cargo-tools buildx scanners node ;;
    public-export) echo rust buildx scanners ;;
    workflow-lint) echo scanners node ;;
    web | idp) echo node ;;
    *) echo "unknown task: $1" >&2; return 1 ;;
  esac
}

case "${1:-}" in
  run)
    [ $# -eq 2 ] || { echo "usage: $0 run <task>" >&2; exit 2; }
    declare -F "task_$2" >/dev/null || { echo "unknown task: $2" >&2; exit 2; }
    if [ "${CI_MEASURE:-0}" = 1 ]; then
      exec bash "$HERE/measure.sh" "$2" bash "$0" run-unmeasured "$2"
    fi
    exec bash "$0" run-unmeasured "$2"
    ;;
  run-unmeasured)
    # When Turborepo stops the run (another task failed, cancellation), stop this task's whole
    # process tree too: an orphaned suite would keep running and hold the CI step open.
    # shellcheck disable=SC2329 # called from the trap
    kill_tree() {
      local c
      for c in $(pgrep -P "$1" 2>/dev/null); do kill_tree "$c"; done
      kill -TERM "$1" 2>/dev/null || true
    }
    "task_$2" &
    child=$!
    trap 'kill_tree "$child"; wait "$child" 2>/dev/null; exit 143' TERM INT HUP
    rc=0
    wait "$child" || rc=$?
    if [ "$rc" -ne 0 ] && [[ " $NONBLOCKING_TASKS " == *" $2 "* && " $UNCACHED_TASKS " == *" $2 "* ]]; then
      echo "::warning title=$2 (non-blocking)::task $2 failed (exit $rc); the run goes on"
      if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
        echo "- :warning: non-blocking task \`$2\` failed (exit $rc)" >>"$GITHUB_STEP_SUMMARY"
      fi
      rc=0
    fi
    exit "$rc"
    ;;
  # What ci.yml's Plan step records about dist/release for a pull request (HEAD: the merge of the
  # pull request into its base, HEAD^1): nothing when the pull request leaves it unchanged (the
  # release commits of cd-dist arrive through the base), else its tree, or `deleted`. Without a
  # merge commit (no base to compare with), counted as changed.
  # Optional argument: the repository (default: this one).
  dist-release-edit)
    r=${2:-.}
    if ! git -C "$r" rev-parse -q --verify HEAD^2 >/dev/null || ! git -C "$r" diff --quiet HEAD^1 HEAD -- dist/release; then
      git -C "$r" rev-parse -q --verify HEAD:dist/release || echo deleted
    fi
    ;;
  needs)
    shift
    for t in "$@"; do needs "$t"; done | tr ' ' '\n' | sed '/^$/d' | sort -u
    ;;
  prereqs)
    missing=""
    for c in $PREREQS; do command -v "$c" >/dev/null 2>&1 || missing="$missing $c"; done
    docker compose version >/dev/null 2>&1 || missing="$missing docker-compose-plugin"
    docker buildx version >/dev/null 2>&1 || missing="$missing docker-buildx-plugin"
    python3 -c 'import yaml' 2>/dev/null || command -v ruby >/dev/null 2>&1 || missing="$missing python3-yaml"
    # Disk clean-up before image builds (ci.yml) needs sudo without a password prompt.
    sudo -n true 2>/dev/null || missing="$missing passwordless-sudo"
    if [ -n "$missing" ]; then
      echo "::error title=Machine prerequisites::missing on this runner:$missing (see docs/ci.md, Switching to another machine)"
      exit 1
    fi
    # shellcheck disable=SC2086 # the list, split on purpose
    echo "machine prerequisites present: $(printf "%s " $PREREQS)docker-compose docker-buildx python3-yaml passwordless-sudo"
    ;;
  published)
    printf '%s\n' "$PUBLISHED_TASKS"
    ;;
  # Optional argument: the repository (default: this one).
  install-scripts)
    r=${2:-.}
    found=$(for f in $LOCKFILES; do
      jq -r --arg f "$f" '.packages // {} | to_entries[] | select(.value.hasInstallScript == true) | "\($f): \(.key)"' "$r/$f"
    done)
    if [ -n "$found" ]; then
      echo "::error title=Package with an install script::$(printf '%s' "$found" | tr '\n' ' ')- CI installs with --ignore-scripts, so this package would be installed without the script it declares. Review it, then replace it or document the exception in docs/ci.md."
      printf '%s\n' "$found" >&2
      exit 1
    fi
    echo "no package with an install script in: $LOCKFILES"
    ;;
  uncached)
    printf '%s\n' "$UNCACHED_TASKS"
    ;;
  cache-scopes)
    docker_cache_from_scopes
    ;;
  list)
    printf '%s\n' "$TASKS" | tr -s ' \n' ' ' | sed 's/ $//'; echo
    ;;
  *)
    echo "usage: $0 run <task> | needs <task>... | list | uncached | published | cache-scopes | install-scripts [repo] | prereqs | dist-release-edit [repo]" >&2
    exit 2
    ;;
esac
