#!/usr/bin/env bash
# End-to-end harness for the native materialized-facet image against the real GitHub
# repository used by the CD live suite. The gateway uses declarative dev identities
# (HTTP Basic username plus the fixed password x), while the gateway uses the admin
# token only for synchronization and conditional upstream writes.
#
# Usage:
#   tests/e2e/run-facet-live-github.sh               full run (G1a through G6)
#   tests/e2e/run-facet-live-github.sh --reset-only  reset the repository and release lock
#
# Inputs:
#   CD_E2E_GITHUB_TOKEN  required GitHub token with write access to the test repository
#   CD_E2E_REPO          default gitfacet/git-acl-cd-e2e
#   GITACL_IMAGE         default gitfacet-oss:native
#   CD_E2E_PORT          default 18081
#   CD_E2E_RUN_ID        lock owner identifier
#   CD_E2E_LOCK_WAIT_SECS lock wait budget, default 600
#   KEEP=1               retain the container and work directory
#
# All output is sent through redact. User credentials use per-user HTTP Basic auth headers
# injected via Git environment variables. No OIDC configuration or client key is used.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
LIVE="$HERE/live"

usage() { sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; }
MODE=full
case "${1:-}" in
  "") ;;
  --reset-only) MODE=reset ;;
  -h | --help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac

if [ -z "${CD_E2E_GITHUB_TOKEN:-}" ]; then
  echo "run-facet-live-github: CD_E2E_GITHUB_TOKEN is empty; harness cannot run" >&2
  exit 2
fi
CD_E2E_TOKEN_B64="$(printf 'x-access-token:%s' "$CD_E2E_GITHUB_TOKEN" | base64 | tr -d '\r\n')"
export CD_E2E_GITHUB_TOKEN CD_E2E_TOKEN_B64
if [ -n "${GITHUB_ACTIONS:-}" ]; then
  echo "::add-mask::$CD_E2E_GITHUB_TOKEN"
  echo "::add-mask::$CD_E2E_TOKEN_B64"
fi

CD_E2E_REPO="${CD_E2E_REPO:-gitfacet/git-acl-cd-e2e}"
GITACL_IMAGE="${GITACL_IMAGE:-gitfacet-oss:native}"
GW_PORT="${CD_E2E_PORT:-18081}"
GW="http://127.0.0.1:$GW_PORT"
WORK="$HERE/.work/facet-live"
RUN_ID="${CD_E2E_RUN_ID:-}"
if [ -z "$RUN_ID" ] && [ -n "${GITHUB_RUN_ID:-}" ]; then RUN_ID="gha-$GITHUB_RUN_ID"; fi
RUN_ID="${RUN_ID:-local-$(hostname -s 2>/dev/null || echo host)}"
LOCK_REF=refs/locks/cd-e2e-live
LOCK_STALE_SECS=2700
LOCK_WAIT_SECS="${CD_E2E_LOCK_WAIT_SECS:-600}"
SEED_SHA="$(tr -d '[:space:]' <"$LIVE/SEED_SHA")"
export CD_E2E_REPO WORK GW

# shellcheck source=tests/e2e/live/lib.sh
source "$LIVE/lib.sh"

for bin in git curl python3 base64; do
  command -v "$bin" >/dev/null || { echo "missing prerequisite: $bin" >&2; exit 2; }
done
for bin in docker openssl; do
  command -v "$bin" >/dev/null || { echo "missing prerequisite: $bin" >&2; exit 2; }
done

mkdir -p "$WORK" "$WORK/cache"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/facet-live.XXXXXX")"

# Git is independent from host configuration and all clients use the same deterministic defaults.
export GIT_CONFIG_NOSYSTEM=1
export GIT_TERMINAL_PROMPT=0
export GIT_CONFIG_GLOBAL="$SCRATCH/gitconfig"
cat >"$GIT_CONFIG_GLOBAL" <<'GITCONFIG'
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
GITCONFIG

exec 3>&1 4>&2
exec > >(redact) 2>&1
REDACT_PID=$!

LOCK_HELD=""
LOCK_SHA=""
CONTAINER=""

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
  if [ -n "$LOCK_HELD" ]; then release_lock; fi
  if [ -z "${KEEP:-}" ]; then
    rm -rf "$WORK"/home "$WORK"/c "$WORK"/admin-* "$WORK"/before-* "$WORK"/idp
    rm -rf "$WORK/cache"
  fi
  rm -rf "$SCRATCH"
  exec 1>&3 2>&4
  wait "$REDACT_PID" 2>/dev/null
  exit "$rc"
}
trap cleanup EXIT

# --- GitHub administrator and distributed lock ------------------------------------------

gh_git() {
  GIT_TERMINAL_PROMPT=0 \
    GIT_CONFIG_COUNT=2 \
    GIT_CONFIG_KEY_0=http.https://github.com/.extraheader \
    GIT_CONFIG_VALUE_0="AUTHORIZATION: basic ${CD_E2E_TOKEN_B64}" \
    GIT_CONFIG_KEY_1=credential.helper \
    GIT_CONFIG_VALUE_1='' \
    git "$@"
}

gh_url() { printf '%s' "${CD_E2E_REMOTE_URL:-https://github.com/$CD_E2E_REPO.git}"; }
gh_head() { gh_git ls-remote "$(gh_url)" "refs/heads/$1" | awk '{print $1}'; }

lock_repo() {
  local repo="$SCRATCH/lock"
  if [ ! -d "$repo" ]; then git init -q "$repo"; fi
  printf '%s' "$repo"
}

acquire_lock() {
  local repo deadline current msg ts owner tree
  repo="$(lock_repo)"
  tree="$(git -C "$repo" hash-object -w -t tree /dev/null)"
  LOCK_SHA="$(GIT_AUTHOR_NAME='GitFacet CD' GIT_AUTHOR_EMAIL=cd@gitfacet.test \
    GIT_COMMITTER_NAME='GitFacet CD' GIT_COMMITTER_EMAIL=cd@gitfacet.test \
    git -C "$repo" commit-tree "$tree" -m "cd-e2e-live lock run=$RUN_ID time=$(date -u +%Y-%m-%dT%H:%M:%SZ)")"
  deadline=$(($(date +%s) + LOCK_WAIT_SECS))
  while :; do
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
    if [ "$(date +%s)" -gt "$deadline" ]; then die "lock $LOCK_REF still held after ${LOCK_WAIT_SECS}s"; fi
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

SEED_DIR="$SCRATCH/seed"
reset_remote() {
  local refs=() ref
  rm -rf "$SEED_DIR"
  bash "$LIVE/seed.sh" "$SEED_DIR" >/dev/null || die "seed.sh: commit differs from SEED_SHA"
  gh_git -C "$SEED_DIR" push -q --force "$(gh_url)" "$SEED_SHA:refs/heads/main" || die "reset: force push of main denied"
  while read -r ref; do
    case "$ref" in
      HEAD | refs/heads/main | "$LOCK_REF" | refs/pull/* | *'^{}') ;;
      *) refs+=(":$ref") ;;
    esac
  done < <(gh_git ls-remote "$(gh_url)" | awk '{print $2}')
  if [ "${#refs[@]}" -gt 0 ]; then
    gh_git -C "$SEED_DIR" push -q "$(gh_url)" "${refs[@]}" || die "reset: ref deletion denied"
  fi
  [ "$(gh_head main)" = "$SEED_SHA" ] || die "reset: main does not equal SEED_SHA"
  log "test repository reset to $SEED_SHA"
}

if [ "$MODE" = reset ]; then
  acquire_lock
  reset_remote
  release_lock
  exit 0
fi

docker image inspect "$GITACL_IMAGE" >/dev/null 2>&1 || die "image $GITACL_IMAGE not found"
rm -rf "$WORK"/home "$WORK"/c "$WORK"/admin-* "$WORK"/before-*
mkdir -p "$WORK/home" "$WORK/c" "$WORK/cache"
chmod 0777 "$WORK/cache"
: >"$WORK/client-output.log"
acquire_lock
reset_remote

# --- Native gateway ----------------------------------------------------------------------

CONTAINER="facet-e2e-live-$$"
export GITACL_UPSTREAM_TOKEN="$CD_E2E_GITHUB_TOKEN"
GITHUB_TOKEN="$CD_E2E_GITHUB_TOKEN" docker run -d --name "$CONTAINER" --network host \
  -v "$WORK/cache:/cache" \
  -e IDENTITY_PROVIDER=dev \
  -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITACL_REPO="$CD_E2E_REPO" \
  -e GITACL_UPSTREAM_TOKEN \
  -e GITHUB_TOKEN \
  -e GITACL_LISTEN="0.0.0.0:$GW_PORT" \
  -e PORT="$GW_PORT" \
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
log "native gateway $GITACL_IMAGE is ready for github.com/$CD_E2E_REPO"

# --- Per-user Basic credentials ----------------------------------------------------------

init_user_home() {
  local id="$1" home="$WORK/home/$1"
  mkdir -p "$home"
  chmod 700 "$home"
}
for id in alice bob etienne; do init_user_home "$id"; done

facet_git() {
  local id="$1" basic_b64
  shift
  basic_b64="$(printf '%s:x' "$id" | base64 | tr -d '\r\n')"
  HOME="$WORK/home/$id" GIT_TERMINAL_PROMPT=0 \
    GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$GIT_CONFIG_GLOBAL" \
    GIT_CONFIG_COUNT=2 \
    GIT_CONFIG_KEY_0="http.${GW}/.extraheader" \
    GIT_CONFIG_VALUE_0="Authorization: Basic ${basic_b64}" \
    GIT_CONFIG_KEY_1=credential.helper \
    GIT_CONFIG_VALUE_1='' \
    git -c "user.name=$id" -c "user.email=$id@users.noreply.gitfacet.com" "$@"
}

FACET_OUT=""
GW_OUT=""
facet_run() {
  local id="$1" rc=0
  shift
  FACET_OUT="$(facet_git "$id" "$@" 2>&1)" || rc=$?
  GW_OUT="$FACET_OUT"
  printf '### [%s] git %s (code %s)\n%s\n' "$id" "$*" "$rc" "$FACET_OUT" | redact >>"$WORK/client-output.log"
  return "$rc"
}

facet_url() { printf '%s/%s.git' "$GW" "$CD_E2E_REPO"; }
ADMIN=""
admin_clone() {
  ADMIN="$WORK/admin-$1"
  rm -rf "$ADMIN"
  gh_git clone -q "$(gh_url)" "$ADMIN" || { fail "direct admin clone"; return 1; }
}

fresh_clone() {
  CLONE="$WORK/c/$1-$2"
  rm -rf "$CLONE"
  facet_run "$1" clone -q "$(facet_url)" "$CLONE" || {
    fail "clone $1: $(tail -n 3 <<<"$FACET_OUT")"
    return 1
  }
}

commit_all() {
  local d="$1" id="$2" message="$3"
  git -C "$d" add -A &&
    git -C "$d" -c user.name="$id" -c user.email="$id@users.noreply.gitfacet.com" commit -q -m "$message"
}

assert_main() { assert_github_main "$1"; }

# Hidden objects from the seed. Additional hidden objects are appended by G4b and G5.
HIDDEN_OIDS="$(git -C "$SEED_DIR" rev-parse HEAD:direction HEAD:direction/strategie.md \
  HEAD:rh HEAD:rh/confidentiel HEAD:rh/confidentiel/salaires.md | tr '\n' ' ')"

# --- G1 reads and the three independent hidden-object barriers --------------------------

case_g1a() {
  fresh_clone alice g1a || return 1
  [ -f "$CLONE/dev/notes.md" ] && [ -f "$CLONE/README.md" ] || { fail "alice visible files missing"; return 1; }
  [ ! -e "$CLONE/direction" ] && [ ! -e "$CLONE/rh" ] || { fail "alice sees hidden directories"; return 1; }
  assert_hidden_absent "$CLONE"
}

case_g1b() {
  local d="$WORK/c/alice-g1a" oid shallow partial
  [ -d "$d/.git" ] || { fail "G1a clone missing"; return 1; }
  for oid in $HIDDEN_OIDS; do
    if facet_run alice -C "$d" fetch -q origin "$oid"; then
      fail "hidden object fetch accepted: $oid"
      return 1
    fi
  done
  shallow="$WORK/c/alice-g1b-depth"
  rm -rf "$shallow"
  facet_run alice clone -q --depth 1 "$(facet_url)" "$shallow" || return 1
  assert_hidden_absent "$shallow" || return 1
  partial="$WORK/c/alice-g1b-partial"
  rm -rf "$partial"
  facet_run alice clone -q --filter=blob:none "$(facet_url)" "$partial" || return 1
  assert_hidden_absent "$partial"
}

case_g1c() {
  fresh_clone bob g1c || return 1
  assert_hidden_absent "$CLONE" || return 1
  fresh_clone etienne g1c || return 1
  grep -q MARQUEUR_DIRECTION_7f3a "$CLONE/direction/strategie.md" || { fail "etienne lacks direction marker"; return 1; }
  grep -q MARQUEUR_SALAIRES_42 "$CLONE/rh/confidentiel/salaires.md" || { fail "etienne lacks salary marker"; return 1; }
}

# --- G2 denied writes --------------------------------------------------------------------

case_g2a() {
  local rc=0
  fresh_clone alice g2a || return 1
  mkdir -p "$CLONE/direction"
  printf 'unauthorized hidden write\n' >"$CLONE/direction/intruder.md"
  commit_all "$CLONE" alice "G2a: write hidden direction" || return 1
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_main "$SEED_SHA"
}

case_g2b() {
  local rc=0
  fresh_clone bob g2b || return 1
  printf 'unauthorized read-only edit\n' >>"$CLONE/README.md"
  commit_all "$CLONE" bob "G2b: bob edits README" || return 1
  facet_run bob -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_main "$SEED_SHA"
}

case_g2c() {
  local rc=0
  fresh_clone alice g2c || return 1
  printf 'unauthorized branch\n' >>"$CLONE/README.md"
  commit_all "$CLONE" alice "G2c: unauthorized branch" || return 1
  facet_run alice -C "$CLONE" push origin HEAD:refs/heads/unauthorized || rc=$?
  assert_refused "$rc" || return 1
  [ -z "$(gh_head unauthorized)" ] || { fail "unauthorized branch exists"; return 1; }
  rc=0
  facet_run alice -C "$CLONE" push origin HEAD:refs/tags/g2-tag || rc=$?
  assert_refused "$rc"
}

case_g2d() {
  local rc=0
  fresh_clone alice g2d || return 1
  printf 'version: 2\ninherit: true\ngrants:\n  "@all": write\n' >"$CLONE/dev/.permissions"
  commit_all "$CLONE" alice "G2d: edit dev permissions" || return 1
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_main "$SEED_SHA"
}

case_g2e() {
  local rc=0
  fresh_clone alice g2e || return 1
  facet_run alice -C "$CLONE" push origin :main || rc=$?
  assert_refused "$rc" || return 1
  assert_main "$SEED_SHA" || return 1
  rc=0
  git -C "$CLONE" -c user.name=alice -c user.email=alice@users.noreply.gitfacet.com commit --allow-empty -q --amend -m 'G2e: force update' || return 1
  facet_run alice -C "$CLONE" push --force origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_main "$SEED_SHA"
}

case_g2f() {
  local rc=0
  fresh_clone alice g2f || return 1
  git -C "$CLONE" checkout -q -b g2-side
  printf 'merge side\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "G2f: side commit" || return 1
  git -C "$CLONE" checkout -q main
  git -C "$CLONE" -c user.name=alice -c user.email=alice@users.noreply.gitfacet.com \
    merge --no-ff -q -m 'G2f: merge commit' g2-side || return 1
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_main "$SEED_SHA"
}

# --- G3 accepted deterministic three-commit push ----------------------------------------

G3_MSGS=('G3: create dev/facet-live.md' 'G3: edit dev/notes.md' 'G3: delete dev/a-supprimer.md')
case_g3() {
  local cmd_new new_facet_tip got want p
  fresh_clone alice g3 || return 1
  printf 'Created by facet-live\n' >"$CLONE/dev/facet-live.md"
  commit_all "$CLONE" alice "${G3_MSGS[0]}" || return 1
  printf 'G3 addition\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "${G3_MSGS[1]}" || return 1
  git -C "$CLONE" rm -q dev/a-supprimer.md || return 1
  commit_all "$CLONE" alice "${G3_MSGS[2]}" || return 1
  cmd_new="$(git -C "$CLONE" rev-parse HEAD)"
  facet_run alice -C "$CLONE" push origin HEAD:main || { fail "G3 push denied"; return 1; }
  admin_clone g3 || return 1
  got="$(git -C "$ADMIN" rev-list --count "$SEED_SHA..HEAD")"
  [ "$got" = 3 ] || { fail "G3 has $got commits above seed"; return 1; }
  want="$(printf 'alice|alice@users.noreply.gitfacet.com|%s\n' "${G3_MSGS[@]}")"
  [ "$(git -C "$ADMIN" log --reverse --format='%an|%ae|%s' "$SEED_SHA..HEAD")" = "$want" ] || { fail "G3 authors or messages differ"; return 1; }
  [ ! -e "$ADMIN/dev/a-supprimer.md" ] || { fail "G3 deleted file remains"; return 1; }
  for p in direction rh .org .permissions; do
    [ "$(git -C "$ADMIN" rev-parse "HEAD:$p")" = "$(git -C "$ADMIN" rev-parse "$SEED_SHA:$p")" ] || { fail "G3 changed $p"; return 1; }
  done
  fresh_clone alice g3-refetch || return 1
  new_facet_tip="$(git -C "$CLONE" rev-parse HEAD)"
  [ "$new_facet_tip" = "$cmd_new" ] || { fail "G3 facet tip $new_facet_tip differs from cmd.new $cmd_new"; return 1; }
  [ "$(git -C "$WORK/c/alice-g3" rev-parse HEAD)" = "$cmd_new" ] || { fail "G3 local HEAD differs from cmd.new"; return 1; }
}

# --- G4 races and freshness --------------------------------------------------------------

case_g4a() {
  local rc=0 admin_sha head
  fresh_clone alice g4a || return 1
  admin_clone g4a || return 1
  printf 'G4a admin README\n' >>"$ADMIN/README.md"
  git -C "$ADMIN" -c user.name='GitFacet Admin' -c user.email=admin@gitfacet.test commit -qam 'G4a: direct visible admin commit' || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "G4a direct admin push"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  printf 'G4a alice note\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice 'G4a: alice note after admin commit' || return 1
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  [ "$rc" -ne 0 ] || { fail "G4a stale push accepted"; return 1; }
  assert_main "$admin_sha" || return 1
  facet_run alice -C "$CLONE" pull -q --rebase origin main || { fail "G4a pull --rebase failed"; return 1; }
  facet_run alice -C "$CLONE" push origin HEAD:main || { fail "G4a push after rebase failed"; return 1; }
  gh_git -C "$ADMIN" fetch -q origin main
  head="$(git -C "$ADMIN" rev-parse FETCH_HEAD)"
  git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" "$head" || { fail "G4a admin commit lost"; return 1; }
  git -C "$ADMIN" log --format=%s "$head" | grep -qxF 'G4a: alice note after admin commit' || { fail "G4a alice commit missing"; return 1; }
}

case_g4b() {
  local rc=0 admin_sha admin_dir cmd_new new_facet_tip
  fresh_clone alice g4b || return 1
  admin_clone g4b || return 1
  printf 'G4b hidden admin revision\n' >>"$ADMIN/direction/strategie.md"
  git -C "$ADMIN" -c user.name='GitFacet Admin' -c user.email=admin@gitfacet.test commit -qam 'G4b: direct hidden admin commit' || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "G4b direct admin push"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  admin_dir="$(git -C "$ADMIN" rev-parse HEAD:direction)"
  HIDDEN_OIDS="$HIDDEN_OIDS $admin_dir $(git -C "$ADMIN" rev-parse HEAD:direction/strategie.md)"
  printf 'G4b alice note\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice 'G4b: alice note after hidden advance' || return 1
  cmd_new="$(git -C "$CLONE" rev-parse HEAD)"
  facet_run alice -C "$CLONE" push origin HEAD:main || { fail "G4b invisible advance rejected"; return 1; }
  gh_git -C "$ADMIN" fetch -q origin main
  git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" FETCH_HEAD || { fail "G4b admin commit lost"; return 1; }
  [ "$(git -C "$ADMIN" rev-parse FETCH_HEAD:direction)" = "$admin_dir" ] || { fail "G4b hidden direction changed"; return 1; }
  fresh_clone alice g4b-refetch || return 1
  new_facet_tip="$(git -C "$CLONE" rev-parse HEAD)"
  [ "$new_facet_tip" = "$cmd_new" ] || { fail "G4b facet tip differs from cmd.new"; return 1; }
}

case_g4c() {
  local rc=0 revoke_sha
  fresh_clone alice g4c || return 1
  admin_clone g4c || return 1
  cat >"$ADMIN/dev/.permissions" <<'YAML'
version: 2
inherit: true
grants:
  "@dev": read
YAML
  git -C "$ADMIN" -c user.name='GitFacet Admin' -c user.email=admin@gitfacet.test commit -qam 'G4c: revoke alice dev write access' || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "G4c direct revoke push"; return 1; }
  revoke_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  printf 'G4c race write\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice 'G4c: write after out-of-band revoke' || return 1
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  [ "$rc" -ne 0 ] || { fail "G4c stale post-revoke push accepted"; return 1; }
  assert_main "$revoke_sha" || return 1
  facet_run alice -C "$CLONE" pull -q --rebase origin main || { fail "G4c pull --rebase failed"; return 1; }
  rc=0
  facet_run alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" || return 1
  assert_main "$revoke_sha"
}

# --- G5 grant and revoke -----------------------------------------------------------------

case_g5() {
  local grant_sha revoke_sha bob_dir oid grant_oids objects
  admin_clone g5 || return 1
  cat >"$ADMIN/rh/confidentiel/.permissions" <<'YAML'
version: 2
inherit: false
grants:
  etienne: admin
  bob: read
YAML
  git -C "$ADMIN" -c user.name='GitFacet Admin' -c user.email=admin@gitfacet.test commit -qam 'G5: grant bob read access to rh/confidentiel' || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "G5 grant push"; return 1; }
  grant_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  grant_oids="$(git -C "$ADMIN" rev-parse HEAD:rh HEAD:rh/confidentiel HEAD:rh/confidentiel/.permissions HEAD:rh/confidentiel/salaires.md)"
  fresh_clone bob g5-grant || return 1
  bob_dir="$CLONE"
  [ -f "$bob_dir/rh/confidentiel/salaires.md" ] || { fail "G5 bob grant view missing"; return 1; }
  grep -q MARQUEUR_SALAIRES_42 "$bob_dir/rh/confidentiel/salaires.md" || { fail "G5 bob grant marker missing"; return 1; }
  [ "$(git -C "$bob_dir" log --format=%s -- rh/confidentiel | tail -n 1)" = 'G5: grant bob read access to rh/confidentiel' ] || { fail "G5 pre-grant history leaked"; return 1; }
  [ "$(git -C "$bob_dir" log --format=%s -- rh/confidentiel | wc -l | tr -d ' ')" = 1 ] || { fail "G5 more than one rh history commit"; return 1; }
  cat >"$ADMIN/rh/confidentiel/.permissions" <<'YAML'
version: 2
inherit: false
grants:
  etienne: admin
YAML
  git -C "$ADMIN" -c user.name='GitFacet Admin' -c user.email=admin@gitfacet.test commit -qam 'G5: revoke bob read access' || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "G5 revoke push"; return 1; }
  revoke_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  facet_run bob -C "$bob_dir" fetch -q origin main || { fail "G5 bob refresh after revoke"; return 1; }
  facet_run bob -C "$bob_dir" reset --hard -q origin/main || { fail "G5 bob checkout after revoke"; return 1; }
  [ ! -e "$bob_dir/direction" ] && [ ! -e "$bob_dir/rh" ] || { fail "G5 bob working tree still shows direction/ or rh/"; return 1; }
  if git -C "$bob_dir" log --all --name-only --format= | grep -Eq '^(direction|rh)/'; then
    fail "G5 bob refreshed history still references direction/ or rh/"
    return 1
  fi
  objects="$(git -C "$bob_dir" rev-list --objects --all)"
  for oid in $grant_oids; do
    if grep -q "^$oid" <<<"$objects"; then
      fail "G5 revoked object remains reachable: $oid"
      return 1
    fi
  done
  fresh_clone bob g5-revoke || return 1
  assert_hidden_absent "$CLONE" || return 1
  objects="$(git -C "$CLONE" rev-list --objects --all)"
  for oid in $grant_oids; do
    if grep -q "^$oid" <<<"$objects"; then
      fail "G5 fresh clone reaches revoked object: $oid"
      return 1
    fi
    if GIT_NO_LAZY_FETCH=1 git -C "$CLONE" cat-file -e "$oid" 2>/dev/null; then
      fail "G5 fresh clone contains revoked object: $oid"
      return 1
    fi
    if facet_run bob -C "$CLONE" fetch -q origin "$oid"; then
      fail "G5 direct revoked object fetch accepted: $oid"
      return 1
    fi
  done
  assert_main "$revoke_sha"
}

# --- G6 reconstruct facets.git without restarting ---------------------------------------

case_g6() {
  local before after before_log after_log found
  fresh_clone alice g6-before || return 1
  before="$(git -C "$CLONE" rev-parse HEAD)"
  before_log="$(git -C "$CLONE" log --format=%H)"
  found="$(docker exec "$CONTAINER" sh -c 'find /cache -name facets.git -type d -print 2>/dev/null' || true)"
  [ -n "$found" ] || { fail "G6 facets.git was not found in mounted cache"; return 1; }
  if ! docker exec "$CONTAINER" sh -c 'find /cache -type d -name facets.git -prune -exec rm -rf {} +'; then
    docker exec --user 0 "$CONTAINER" sh -c 'find /cache -type d -name facets.git -prune -exec rm -rf {} +'
  fi
  found="$(docker exec "$CONTAINER" sh -c 'find /cache -name facets.git -type d -print 2>/dev/null' || true)"
  [ -z "$found" ] || { fail "G6 facets.git still exists after removal: $found"; return 1; }
  fresh_clone alice g6-after || return 1
  after="$(git -C "$CLONE" rev-parse HEAD)"
  after_log="$(git -C "$CLONE" log --format=%H)"
  [ "$after" = "$before" ] || { fail "G6 rebuilt facet tip differs"; return 1; }
  [ "$after_log" = "$before_log" ] || { fail "G6 rebuilt facet commit OIDs differ"; return 1; }
  assert_hidden_absent "$CLONE"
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

run_case 'G1a alice filtered clone' case_g1a
run_case 'G1b hidden OIDs, shallow clone and partial clone denied' case_g1b
run_case 'G1c bob filtered view and etienne full view' case_g1c
run_case 'G2a hidden direction write denied' case_g2a
run_case 'G2b bob read-only README write denied' case_g2b
run_case 'G2c unauthorized branch and tag denied' case_g2c
run_case 'G2d permissions edit denied' case_g2d
run_case 'G2e branch deletion and force push denied' case_g2e
run_case 'G2f merge commit denied' case_g2f
run_case 'G3 deterministic three-commit push and facet tip invariant' case_g3
run_case 'G4a stale visible parent requires rebase' case_g4a
run_case 'G4b invisible hidden advance accepted' case_g4b
run_case 'G4c out-of-band revoke race denied' case_g4c
run_case 'G5 live grant then revoke' case_g5
run_case 'G6 facets.git deletion and deterministic recovery' case_g6

echo
echo "facet-live: $PASS/$((PASS + FAIL)) scenarios OK"
[ "$FAIL" -eq 0 ]
