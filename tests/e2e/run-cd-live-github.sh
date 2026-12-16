#!/usr/bin/env bash
# End-to-end harness against real GitHub: the image built from the distributable folder,
# run as in production in front of https://github.com/gitfacet/git-acl-cd-e2e, filters
# reads and only writes to GitHub what is permitted. Identities: local mock OIDC provider
# (tests/e2e/oidc/mock-idp.py) and real `gfct` binary.
#
# Usage:
#   tests/e2e/run-cd-live-github.sh               full run (L1a through L6)
#   tests/e2e/run-cd-live-github.sh --reset-only  reset test repository and release lock
#
# Inputs (environment):
#   CD_E2E_GITHUB_TOKEN  required: token with write access to the test repository
#   CD_E2E_REPO          default gitfacet/git-acl-cd-e2e
#   GITACL_IMAGE         default git-acl-release:live (already built image)
#   GFCT_BIN             default: `gfct` in PATH, else cli/target/release/gfct
#   CD_E2E_PORT          default 18080 (gateway port, host network)
#   CD_E2E_RUN_ID        identifier stored in the lock (default: GitHub run or hostname)
#   KEEP=1               keep container and working directories
#   CD_E2E_REMOTE_URL    (local test only) bare repo instead of GitHub for --reset-only
#
# The token never appears in any URL or command line; all output from this script and all
# its logs go through a filter that replaces tokens and JWTs with ***.
# Specification: docs/design/infra-iac-cicd-blueprint.md §5, docs/design/opus-infra-package.md §6.4.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
LIVE="$HERE/live"

usage() { sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; }

MODE=full
case "${1:-}" in
  "") ;;
  --reset-only) MODE=reset ;;
  -h | --help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac

# --- 1. Guard and masking ----------------------------------------------------------------
if [ -z "${CD_E2E_GITHUB_TOKEN:-}" ]; then
  echo "run-cd-live-github: CD_E2E_GITHUB_TOKEN is empty; harness cannot run (skipping would allow deploy through)" >&2
  exit 2
fi
CD_E2E_TOKEN_B64="$(printf 'x-access-token:%s' "$CD_E2E_GITHUB_TOKEN" | base64 | tr -d '\r\n')"
export CD_E2E_GITHUB_TOKEN CD_E2E_TOKEN_B64
if [ -n "${GITHUB_ACTIONS:-}" ]; then
  # Before redaction filter: GitHub must receive raw values to mask them.
  echo "::add-mask::$CD_E2E_GITHUB_TOKEN"
  echo "::add-mask::$CD_E2E_TOKEN_B64"
fi

CD_E2E_REPO="${CD_E2E_REPO:-gitfacet/git-acl-cd-e2e}"
GITACL_IMAGE="${GITACL_IMAGE:-git-acl-release:live}"
GW_PORT="${CD_E2E_PORT:-18080}"
GW="http://127.0.0.1:$GW_PORT"
WORK="$HERE/.work/cd-live"
RUN_ID="${CD_E2E_RUN_ID:-}"
if [ -z "$RUN_ID" ] && [ -n "${GITHUB_RUN_ID:-}" ]; then RUN_ID="gha-$GITHUB_RUN_ID"; fi
RUN_ID="${RUN_ID:-local-$(hostname -s 2>/dev/null || echo host)}"
LOCK_REF=refs/locks/cd-e2e-live
LOCK_STALE_SECS=2700 # 45 minutes
LOCK_WAIT_SECS="${CD_E2E_LOCK_WAIT_SECS:-600}"
SEED_SHA="$(tr -d '[:space:]' <"$LIVE/SEED_SHA")"
GFCT_BIN="${GFCT_BIN:-}"
export CD_E2E_REPO WORK GW

# shellcheck source=tests/e2e/live/lib.sh
source "$LIVE/lib.sh"

for bin in git curl python3 base64; do
  command -v "$bin" >/dev/null || { echo "missing prerequisite: $bin" >&2; exit 2; }
done

# shellcheck disable=SC1091
. "$HERE/lib/work_marker.sh"
# shellcheck disable=SC1091
. "$HERE/lib/mock_idp.sh"
ensure_e2e_work_marker "$HERE/.work"
mkdir -p "$WORK"
mkdir -p "$WORK/cache"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/cd-live.XXXXXX")"

# Git isolated from host configuration.
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL="$SCRATCH/gitconfig"
cat >"$GIT_CONFIG_GLOBAL" <<'EOF'
[init]
	defaultBranch = main
[advice]
	detachedHead = false
[core]
	hooksPath = /dev/null
	autocrlf = false
[commit]
	gpgsign = false
[pull]
	rebase = true
EOF

# All output passes through the redaction filter.
exec 3>&1 4>&2
exec > >(redact) 2>&1
REDACT_PID=$!

LOCK_HELD=""
LOCK_SHA=""
CONTAINER=""
IDP_PID=""

cleanup() {
  local rc=$?
  set +e
  if [ -n "$CONTAINER" ]; then
    docker logs "$CONTAINER" 2>&1 | redact >"$WORK/container.log"
    if [ -z "${KEEP:-}" ]; then
      docker exec "$CONTAINER" sh -c 'rm -rf /cache/* /cache/.[!.]* /cache/..?*' >/dev/null 2>&1 || true
      docker rm -f "$CONTAINER" >/dev/null 2>&1
    fi
  fi
  if [ -n "$IDP_PID" ]; then
    kill "$IDP_PID" 2>/dev/null
    wait "$IDP_PID" 2>/dev/null
  fi
  if [ -n "$LOCK_HELD" ]; then release_lock; fi
  if [ -z "${KEEP:-}" ]; then
    # gfct directories contain tokens: never leave them behind (or upload them).
    rm -rf "$WORK"/gf-* "$WORK/c" "$WORK/idp" "$WORK/cache"
  fi
  rm -rf "$SCRATCH"
  exec 1>&3 2>&4
  wait "$REDACT_PID" 2>/dev/null
  exit "$rc"
}
trap cleanup EXIT

# --- 3. Lock in test repository -----------------------------------------------------------

lock_repo() {
  local repo="$SCRATCH/lock"
  if [ ! -d "$repo" ]; then git init -q "$repo"; fi
  printf '%s' "$repo"
}

acquire_lock() {
  local repo deadline current msg ts owner tree
  repo="$(lock_repo)"
  tree="$(git -C "$repo" hash-object -w -t tree /dev/null)"
  LOCK_SHA="$(GIT_AUTHOR_NAME="GitFacet CD" GIT_AUTHOR_EMAIL=cd@gitfacet.test \
    GIT_COMMITTER_NAME="GitFacet CD" GIT_COMMITTER_EMAIL=cd@gitfacet.test \
    git -C "$repo" commit-tree "$tree" -m "cd-e2e-live lock run=$RUN_ID time=$(date -u +%Y-%m-%dT%H:%M:%SZ)")"
  deadline=$(($(date +%s) + LOCK_WAIT_SECS))
  while :; do
    # Create only if the ref does not exist.
    if gh_git -C "$repo" push -q "--force-with-lease=$LOCK_REF:" "$(gh_url)" "$LOCK_SHA:$LOCK_REF" 2>/dev/null; then
      LOCK_HELD=1
      log "lock $LOCK_REF acquired (run=$RUN_ID)"
      return 0
    fi
    current="$(gh_git ls-remote "$(gh_url)" "$LOCK_REF" | awk '{print $1}')"
    if [ -n "$current" ] && gh_git -C "$repo" fetch -q "$(gh_url)" "$LOCK_REF" 2>/dev/null; then
      msg="$(git -C "$repo" log -1 --format=%s FETCH_HEAD)"
      ts="$(git -C "$repo" log -1 --format=%ct FETCH_HEAD)"
      owner="$(sed -n 's/.* run=\([^ ]*\).*/\1/p' <<<"$msg")"
      if [ "$owner" = "$RUN_ID" ] || [ $(($(date +%s) - ts)) -gt "$LOCK_STALE_SECS" ]; then
        if gh_git -C "$repo" push -q "--force-with-lease=$LOCK_REF:$current" "$(gh_url)" "$LOCK_SHA:$LOCK_REF" 2>/dev/null; then
          LOCK_HELD=1
          log "lock $LOCK_REF taken over (previous holder: ${owner:-unknown})"
          return 0
        fi
      fi
      log "lock held by ${owner:-unknown}; waiting..."
    elif [ -z "$current" ]; then
      log "lock acquisition rejected with no existing lock; retrying..."
    fi
    if [ "$(date +%s)" -gt "$deadline" ]; then
      die "lock $LOCK_REF still held after ${LOCK_WAIT_SECS}s"
    fi
    sleep 15
  done
}

release_lock() {
  local repo
  repo="$(lock_repo)"
  if gh_git -C "$repo" push -q "--force-with-lease=$LOCK_REF:$LOCK_SHA" "$(gh_url)" ":$LOCK_REF" 2>/dev/null; then
    log "lock $LOCK_REF released"
  else
    log "lock $LOCK_REF: nothing to release (already taken over or deleted)"
  fi
  LOCK_HELD=""
}

# --- 4. Deterministic reset ---------------------------------------------------------------

SEED_DIR="$SCRATCH/seed"

reset_remote() {
  local refs=() ref
  # 1. Initial tree, fixed commit SHA (seed.sh verifies against SEED_SHA).
  rm -rf "$SEED_DIR"
  bash "$LIVE/seed.sh" "$SEED_DIR" >/dev/null || die "seed.sh: commit differs from SEED_SHA"
  # 2. main := SEED_SHA.
  gh_git -C "$SEED_DIR" push -q --force "$(gh_url)" "$SEED_SHA:refs/heads/main" ||
    die "reset: force push of main denied"
  # 3. Delete all other branches or tags (except lock and refs/pull/*).
  while read -r ref; do
    case "$ref" in
      HEAD | refs/heads/main | "$LOCK_REF" | refs/pull/* | *'^{}') ;;
      *) refs+=(":$ref") ;;
    esac
  done < <(gh_git ls-remote "$(gh_url)" | awk '{print $2}')
  if [ "${#refs[@]}" -gt 0 ]; then
    log "deleting ${#refs[@]} remote ref(s)"
    gh_git -C "$SEED_DIR" push -q "$(gh_url)" "${refs[@]}" || die "reset: ref deletion denied"
  fi
  # 4. Readback.
  [ "$(gh_head main)" = "$SEED_SHA" ] || die "reset: main does not equal SEED_SHA"
  log "test repository reset to $SEED_SHA"
}

if [ "$MODE" = reset ]; then
  acquire_lock
  reset_remote
  release_lock
  exit 0
fi

# --- 5. Setup -----------------------------------------------------------------------------

for bin in docker openssl; do
  command -v "$bin" >/dev/null || die "missing prerequisite: $bin"
done
if [ -z "$GFCT_BIN" ]; then GFCT_BIN="$(command -v gfct || true)"; fi
if [ -z "$GFCT_BIN" ]; then GFCT_BIN="$REPO_ROOT/cli/target/release/gfct"; fi
[ -x "$GFCT_BIN" ] || die "gfct not found (GFCT_BIN, PATH, or cli/target/release/gfct)"
docker image inspect "$GITACL_IMAGE" >/dev/null 2>&1 || die "image $GITACL_IMAGE not found"

rm -rf "${WORK:?}"/*
mkdir -p "$WORK/cache"
chmod 0777 "$WORK/cache"
: >"$WORK/client-output.log"

acquire_lock
reset_remote

log "mock identity provider..."
mkdir -p "$WORK/idp"
python3 "$HERE/oidc/mock-idp.py" serve "$WORK/idp" "$WORK/idp/ready.json" >"$WORK/idp.log" 2>&1 &
IDP_PID=$!
wait_mock_idp "$WORK/idp/ready.json" "$IDP_PID" "$WORK/idp.log" || die "mock identity provider not ready"
ISSUER="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["issuer"])' "$WORK/idp/ready.json")"
CA_CERT="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["ca_cert"])' "$WORK/idp/ready.json")"

log "trust bundles (public CAs + test CA)..."
host_bundle=""
for f in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/cert.pem; do
  if [ -s "$f" ]; then host_bundle="$f"; break; fi
done
if [ -z "$host_bundle" ]; then
  host_bundle="$(python3 -c 'import ssl; print(ssl.get_default_verify_paths().cafile or "")')"
fi
[ -s "$host_bundle" ] || die "host CA bundle not found"
TRUST_HOST="$WORK/trust-host.pem"
cat "$host_bundle" "$CA_CERT" >"$TRUST_HOST"
cid="$(docker create "$GITACL_IMAGE")"
docker cp -L "$cid:/etc/ssl/certs/ca-certificates.crt" "$WORK/container-ca.crt" >/dev/null ||
  { docker rm -f "$cid" >/dev/null; die "container CA bundle not found"; }
docker rm -f "$cid" >/dev/null
TRUST_CONTAINER="$WORK/trust-container.pem"
cat "$WORK/container-ca.crt" "$CA_CERT" >"$TRUST_CONTAINER"
chmod 644 "$TRUST_CONTAINER"

log "container $GITACL_IMAGE in front of github.com/$CD_E2E_REPO..."
CONTAINER="cd-e2e-live-$$"
GITHUB_TOKEN="$CD_E2E_GITHUB_TOKEN" docker run -d --name "$CONTAINER" --network host \
  -v "$WORK/cache:/cache" \
  -v "$TRUST_CONTAINER:/etc/gitacl-cd-e2e/trust.pem:ro" \
  -e IDENTITY_PROVIDER=oidc \
  -e OIDC_ISSUER="$ISSUER" \
  -e OIDC_CLI_CLIENT_ID=gfct-cd-e2e \
  -e ORG_DOMAIN=externe.example \
  -e GITHUB_REPO="https://github.com/$CD_E2E_REPO" \
  -e GITHUB_TOKEN \
  -e PORT="$GW_PORT" \
  -e PUBLIC_URL="$GW" \
  -e SSL_CERT_FILE=/etc/gitacl-cd-e2e/trust.pem \
  "$GITACL_IMAGE" >/dev/null || die "docker run"
ready=""
for _ in $(seq 1 90); do
  if curl -fs -o /dev/null "$GW/ready"; then ready=1; break; fi
  sleep 1
done
if [ -z "$ready" ]; then
  docker logs "$CONTAINER" 2>&1 | tail -n 40
  die "gateway not ready after 90s"
fi

log "gfct logins (alice, bob, etienne)..."
for id in alice bob etienne; do
  GF_CONFIG_DIR="$WORK/gf-$id" SSL_CERT_FILE="$TRUST_HOST" \
    BROWSER="$LIVE/fake-browser.sh" FAKE_BROWSER_USER="$id" FAKE_BROWSER_CA="$CA_CERT" \
    "$GFCT_BIN" auth login --url "$GW" --yes --skip-git-config ||
    die "gfct auth login $id"
  # T-CLI-01: directory 0700, hosts.json 0600.
  python3 - "$WORK/gf-$id" <<'PY' || die "gfct directory permissions"
import os, stat, sys
d = sys.argv[1]
dm = stat.S_IMODE(os.stat(d).st_mode)
fm = stat.S_IMODE(os.stat(os.path.join(d, "hosts.json")).st_mode)
assert (dm, fm) == (0o700, 0o600), f"{oct(dm)} {oct(fm)}"
PY
done

# Hidden objects: those from the initial commit (extended by L4b).
HIDDEN_OIDS="$(git -C "$SEED_DIR" rev-parse HEAD:direction HEAD:direction/strategie.md \
  HEAD:rh HEAD:rh/confidentiel HEAD:rh/confidentiel/salaires.md | tr '\n' ' ')"
mkdir -p "$WORK/c"

# --- 6. Scenarios -------------------------------------------------------------------------

# Fresh clone through the gateway: <identity> <name> -> path in CLONE.
CLONE=""
fresh_clone() {
  CLONE="$WORK/c/$1-$2"
  rm -rf "$CLONE"
  gw_git "$1" clone -q "$(gw_url)" "$CLONE" || { fail "clone $1: $(tail -n 3 <<<"$GW_OUT")"; return 1; }
}

commit_all() { # <dir> <identity> <message>
  git -C "$1" add -A &&
    git -C "$1" -c user.name="$2 CD" -c user.email="$2@externe.example" commit -q -m "$3"
}

# Direct admin clone from GitHub (token).
ADMIN=""
admin_clone() {
  ADMIN="$WORK/c/admin-$1"
  rm -rf "$ADMIN"
  gh_git clone -q "$(gh_url)" "$ADMIN" || { fail "direct admin clone"; return 1; }
}

case_l1a() {
  fresh_clone alice l1 || return 1
  if [ ! -f "$CLONE/dev/notes.md" ] || [ ! -f "$CLONE/README.md" ]; then
    fail "dev/notes.md or README.md missing"
    return 1
  fi
  assert_hidden_absent "$CLONE"
}

case_l1b() {
  local d="$WORK/c/alice-l1" oid
  [ -d "$d" ] || { fail "L1a clone missing"; return 1; }
  for oid in $HIDDEN_OIDS; do
    if gw_git alice -C "$d" fetch -q origin "$oid"; then
      fail "fetch of hidden object $oid accepted"
      return 1
    fi
  done
  assert_hidden_absent "$d"
}

case_l1c() {
  fresh_clone bob l1 || return 1
  [ -f "$CLONE/dev/notes.md" ] || { fail "bob: dev/notes.md missing"; return 1; }
  assert_hidden_absent "$CLONE" || return 1
  fresh_clone etienne l1 || return 1
  if ! grep -q MARQUEUR_DIRECTION_7f3a "$CLONE/direction/strategie.md" 2>/dev/null ||
    ! grep -q MARQUEUR_SALAIRES_42 "$CLONE/rh/confidentiel/salaires.md" 2>/dev/null; then
    fail "etienne (admin) does not see direction/ and rh/"
    return 1
  fi
}

case_l2a() {
  local rc=0
  fresh_clone alice l2a || return 1
  mkdir -p "$CLONE/direction"
  printf 'intruder\n' >"$CLONE/direction/intrus.md"
  commit_all "$CLONE" alice "L2a: intrusion in direction/" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

case_l2b() {
  local rc=0
  fresh_clone bob l2b || return 1
  printf 'bob modification\n' >>"$CLONE/README.md"
  commit_all "$CLONE" bob "L2b: bob edits README.md" || return 1
  gw_git bob -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

case_l2c() {
  local rc=0 alice_clone autre_sha p
  fresh_clone alice l2c || return 1
  alice_clone="$CLONE"
  printf 'branch\n' >>"$alice_clone/dev/notes.md"
  commit_all "$alice_clone" alice "L2c: feature branch" || return 1

  gw_git alice -C "$alice_clone" push origin HEAD:refs/tags/cd-live-tag || rc=$?
  assert_refused "$rc" || return 1
  if [ -n "$(gh_git ls-remote "$(gh_url)" refs/tags/cd-live-tag | awk '{print $1}')" ]; then
    fail "tag cd-live-tag created on GitHub"
    return 1
  fi

  fresh_clone bob l2c-bob || return 1
  rc=0
  gw_git bob -C "$CLONE" push origin HEAD:refs/heads/bob-branch || rc=$?
  assert_refused "$rc" || return 1
  if [ -n "$(gh_head bob-branch)" ]; then
    fail "branch bob-branch created on GitHub"
    return 1
  fi

  if ! gw_git alice -C "$alice_clone" push origin HEAD:refs/heads/autre; then
    fail "L2c feature branch creation denied: $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  autre_sha="$(gh_head autre)"
  [ -n "$autre_sha" ] || { fail "branch autre missing on GitHub"; return 1; }
  admin_clone l2c || return 1
  gh_git -C "$ADMIN" fetch -q origin autre || { fail "fetch autre from GitHub"; return 1; }
  if ! git -C "$ADMIN" merge-base --is-ancestor "$SEED_SHA" FETCH_HEAD; then
    fail "SEED_SHA is not an ancestor of autre"
    return 1
  fi
  if ! git -C "$ADMIN" show FETCH_HEAD:dev/notes.md | diff -q - "$alice_clone/dev/notes.md" >/dev/null; then
    fail "autre dev/notes.md mismatch on GitHub"
    return 1
  fi
  for p in direction rh .org .permissions; do
    if [ "$(git -C "$ADMIN" rev-parse "FETCH_HEAD:$p")" != "$(git -C "$ADMIN" rev-parse "$SEED_SHA:$p")" ]; then
      fail "$p modified on GitHub by alice's branch creation"
      return 1
    fi
  done

  rc=0
  gw_git alice -C "$alice_clone" push origin :refs/heads/autre || rc=$?
  assert_refused "$rc" || return 1
  if [ "$(gh_head autre)" != "$autre_sha" ]; then
    fail "branch autre changed after alice delete attempt"
    return 1
  fi

  fresh_clone etienne l2c-del || return 1
  if ! gw_git etienne -C "$CLONE" push origin :refs/heads/autre; then
    fail "etienne branch deletion denied: $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  if [ -n "$(gh_head autre)" ]; then
    fail "branch autre still present on GitHub after etienne deletion"
    return 1
  fi
  assert_github_main "$SEED_SHA"
}

case_l2d() {
  local rc=0
  fresh_clone alice l2d || return 1
  printf 'version: 2\ninherit: true\ngrants:\n  "@all": write\n' >"$CLONE/dev/.permissions"
  commit_all "$CLONE" alice "L2d: widens dev/.permissions" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

case_l2e() {
  local rc=0
  fresh_clone alice l2e || return 1
  gw_git alice -C "$CLONE" push origin :main || rc=$?
  assert_refused "$rc" || return 1
  assert_github_main "$SEED_SHA" || return 1
  rc=0
  git -C "$CLONE" -c user.name="alice CD" -c user.email=alice@externe.example \
    commit -q --amend -m "L2e: history rewrite" || return 1
  gw_git alice -C "$CLONE" push --force origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

L3_MSGS=("L3: create dev/cd-live.md" "L3: edit dev/notes.md" "L3: delete dev/a-supprimer.md")

case_l3() {
  local p want got
  fresh_clone alice l3 || return 1
  printf 'Created by cd-e2e-live\n' >"$CLONE/dev/cd-live.md"
  commit_all "$CLONE" alice "${L3_MSGS[0]}" || return 1
  printf 'L3 addition\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "${L3_MSGS[1]}" || return 1
  git -C "$CLONE" rm -q dev/a-supprimer.md || return 1
  commit_all "$CLONE" alice "${L3_MSGS[2]}" || return 1
  if ! gw_git alice -C "$CLONE" push origin HEAD:main; then
    fail "L3 push denied: $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  admin_clone l3 || return 1
  if ! git -C "$ADMIN" merge-base --is-ancestor "$SEED_SHA" HEAD; then
    fail "SEED_SHA is no longer an ancestor of main"
    return 1
  fi
  got="$(git -C "$ADMIN" rev-list --count "$SEED_SHA..HEAD")"
  [ "$got" = 3 ] || { fail "$got commits above SEED_SHA instead of 3"; return 1; }
  want="$(printf 'alice CD|alice@externe.example|%s\n' "${L3_MSGS[@]}")"
  got="$(git -C "$ADMIN" log --reverse --format='%an|%ae|%s' "$SEED_SHA..HEAD")"
  [ "$got" = "$want" ] || { fail "authors or messages: $got"; return 1; }
  if ! diff -q "$CLONE/dev/cd-live.md" "$ADMIN/dev/cd-live.md" >/dev/null ||
    ! diff -q "$CLONE/dev/notes.md" "$ADMIN/dev/notes.md" >/dev/null ||
    [ -e "$ADMIN/dev/a-supprimer.md" ]; then
    fail "dev/ files do not match on GitHub"
    return 1
  fi
  for p in direction rh .org .permissions; do
    if [ "$(git -C "$ADMIN" rev-parse "HEAD:$p")" != "$(git -C "$ADMIN" rev-parse "$SEED_SHA:$p")" ]; then
      fail "$p modified on GitHub by alice's push"
      return 1
    fi
  done
}

L4A_MSG="L4a: alice note after admin commit"

case_l4a() {
  local rc=0 admin_sha head
  fresh_clone alice l4a || return 1
  admin_clone l4a || return 1
  printf 'Admin edit L4a\n' >>"$ADMIN/README.md"
  git -C "$ADMIN" -c user.name="GitFacet Admin" -c user.email=admin@gitfacet.test \
    commit -qam "L4a: direct admin commit" || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "direct admin push"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"

  printf 'L4a addition\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "$L4A_MSG" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  if [ "$rc" -eq 0 ]; then
    fail "push from stale branch accepted"
    return 1
  fi
  assert_github_main "$admin_sha" || return 1

  if ! gw_git alice -C "$CLONE" pull -q --rebase origin main; then
    fail "pull --rebase: $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  if ! gw_git alice -C "$CLONE" push origin HEAD:main; then
    fail "push after rebase denied: $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  gh_git -C "$ADMIN" fetch -q origin main || return 1
  head="$(git -C "$ADMIN" rev-parse FETCH_HEAD)"
  if ! git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" "$head"; then
    fail "admin commit lost"
    return 1
  fi
  if ! git -C "$ADMIN" log --format=%s "$head" | grep -xF "$L4A_MSG" >/dev/null; then
    fail "alice commit missing from GitHub history"
    return 1
  fi
}

case_l4b() {
  local rc=0 admin_sha admin_dir head
  fresh_clone alice l4b || return 1
  admin_clone l4b || return 1
  printf 'Admin revision L4b\n' >>"$ADMIN/direction/strategie.md"
  git -C "$ADMIN" -c user.name="GitFacet Admin" -c user.email=admin@gitfacet.test \
    commit -qam "L4b: admin commit in direction/" || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "direct admin push"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  admin_dir="$(git -C "$ADMIN" rev-parse HEAD:direction)"
  HIDDEN_OIDS="$HIDDEN_OIDS $admin_dir $(git -C "$ADMIN" rev-parse HEAD:direction/strategie.md)"

  printf 'L4b addition\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "L4b: alice note" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  log "L4b: alice push $([ "$rc" -eq 0 ] && echo accepted || echo "denied (code $rc)")"

  gh_git -C "$ADMIN" fetch -q origin main || return 1
  head="$(git -C "$ADMIN" rev-parse FETCH_HEAD)"
  if ! git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" "$head"; then
    fail "admin commit lost"
    return 1
  fi
  if [ "$(git -C "$ADMIN" rev-parse "$head:direction")" != "$admin_dir" ]; then
    fail "direction/ on GitHub differs from admin commit"
    return 1
  fi
}

case_l5() {
  local id msgs m
  for id in alice bob; do
    fresh_clone "$id" l5 || return 1
    [ -f "$CLONE/dev/cd-live.md" ] || { fail "$id: dev/cd-live.md (L3) missing"; return 1; }
    msgs="$(git -C "$CLONE" log --format=%s)"
    for m in "${L3_MSGS[@]}" "$L4A_MSG"; do
      grep -qxF "$m" <<<"$msgs" || { fail "$id: commit '$m' missing"; return 1; }
    done
    assert_hidden_absent "$CLONE" || return 1
  done
}

case_l6() {
  local d hits=0 objects="$WORK/l6-objects"
  for d in "$WORK"/c/alice-* "$WORK"/c/bob-*; do
    [ -d "$d/.git" ] || continue
    # Through a file, not a pipe: with pipefail, `grep -q` exiting on the first match kills git by
    # SIGPIPE and the leak would be reported as absent.
    # git exits 0 with no output when the object store is empty: that proves nothing either.
    if ! git -C "$d" cat-file --batch-all-objects --batch >"$objects" || [ ! -s "$objects" ]; then
      fail "objects of $d unreadable or empty"
      hits=1
    elif grep -aqE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42' "$objects"; then
      fail "marker found in objects of $d"
      hits=1
    fi
    if grep -rqaE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42' --exclude-dir=.git "$d"; then
      fail "marker found in working tree of $d"
      hits=1
    fi
  done
  if grep -aqE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42' "$WORK/client-output.log"; then
    fail "marker found in gateway output seen by client"
    hits=1
  fi
  [ "$hits" -eq 0 ]
}

PASS=0
FAIL=0
run_case() {
  local name="$1" fn="$2"
  if "$fn"; then
    echo "PASS  $name"
    PASS=$((PASS + 1))
  else
    echo "FAIL  $name"
    FAIL=$((FAIL + 1))
  fi
}

run_case "L1a alice filtered clone" case_l1a
run_case "L1b alice cannot fetch hidden objects" case_l1b
run_case "L1c bob same view, etienne sees everything" case_l1c
run_case "L2a write in direction/ denied" case_l2a
run_case "L2b bob without write permission denied" case_l2b
run_case "L2c tag and unauthorized branch creation denied, feature branch lifecycle" case_l2c
run_case "L2d permissions file edit denied" case_l2d
run_case "L2e branch deletion and force push denied" case_l2e
run_case "L3 three commits accepted, hidden directories intact" case_l3
run_case "L4a stale branch denied then accepted after rebase" case_l4a
run_case "L4b hidden admin commit preserved" case_l4b
run_case "L5 reclones: visible commits present, hidden directories absent" case_l5
run_case "L6 no secret marker received by alice or bob" case_l6

echo
echo "cd-live: $PASS/$((PASS + FAIL)) scenarios OK"
[ "$FAIL" -eq 0 ]
