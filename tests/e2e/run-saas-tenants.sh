#!/usr/bin/env bash
# run-saas-tenants.sh [--reset-only]
#
# Two-tenant test against SaaS staging (cd-saas.yml, e2e-staging job):
#   1. force-push reset of gitfacet/e2e-tenant-a and gitfacet/e2e-tenant-b using the
#      initial tree from tests/e2e/live/seed.sh plus a per-tenant marker;
#   2. Git token for each test account (infra/scripts/clerk-mint-git-token.sh);
#   3. each tenant clones their own repo with a filtered view; neither can read or write
#      the other's repo (403/404, never any content); one allowed push and one denied push
#      per tenant, verified directly on GitHub; zero cross-tenant markers received.
#
# Inputs: GATEWAY_URL, CLERK_SECRET_KEY (test instance), CD_E2E_GITHUB_TOKEN,
#   E2E_USER_IDS (JSON {"tenant-a": "user_...", "tenant-b": "user_..."}, e2e_user_ids output
#   of the staging root), E2E_ORG_IDS (optional, logs only),
#   CLERK_GIT_JWT_TEMPLATE (default git-acl-staging), SAAS_TENANTS_REQUIRED=1 (fail instead
#   of SKIP if an input is missing; set by cd-saas.yml).
# Without these inputs: SKIP, exit 0. --reset-only: reset repos and release locks.
#
# The reset replaces everything in both repositories: never point a demo or a person's work at them.
# To confirm on first live run: SaaS gateway repo URL shape (SAAS_REPO_URL_TEMPLATE).
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
reset_only=0
case ${1:-} in
  '') ;;
  --reset-only) reset_only=1 ;;
  *) echo "usage: run-saas-tenants.sh [--reset-only]" >&2; exit 64 ;;
esac

tenants=(tenant-a tenant-b)
declare_repo() { echo "gitfacet/e2e-$1"; }
email_of() { case $1 in tenant-a) echo e2e-a@gitfacet.test ;; tenant-b) echo e2e-b@gitfacet.test ;; esac; }
identity_of() { echo "e2e-$1"; }
marker_of() { case $1 in tenant-a) echo MARQUEUR_LOCATAIRE_A_31c9 ;; tenant-b) echo MARQUEUR_LOCATAIRE_B_8e04 ;; esac; }
other_of() { case $1 in tenant-a) echo tenant-b ;; tenant-b) echo tenant-a ;; esac; }

missing=()
[[ -n ${CD_E2E_GITHUB_TOKEN:-} ]] || missing+=(CD_E2E_GITHUB_TOKEN)
if ((!reset_only)); then
  for v in GATEWAY_URL CLERK_SECRET_KEY E2E_USER_IDS; do [[ -n ${!v:-} ]] || missing+=("$v"); done
fi
if ((${#missing[@]} > 0)); then
  if [[ ${SAAS_TENANTS_REQUIRED:-0} == 1 ]]; then
    echo "run-saas-tenants: missing inputs: ${missing[*]}" >&2
    exit 2
  fi
  echo "SKIP run-saas-tenants: live inputs absent (${missing[*]})"
  exit 0
fi

seed=$root/tests/e2e/live/seed.sh
if [[ ! -f $seed ]]; then
  echo "run-saas-tenants: $seed not found (provided by cd-e2e-live batch)" >&2
  exit 2
fi

basic=$(printf 'x-access-token:%s' "$CD_E2E_GITHUB_TOKEN" | base64 | tr -d '\n')
if [[ -n ${GITHUB_ACTIONS:-} ]]; then
  echo "::add-mask::$CD_E2E_GITHUB_TOKEN"
  echo "::add-mask::$basic"
fi
template=${CLERK_GIT_JWT_TEMPLATE:-git-acl-staging}
gateway=${GATEWAY_URL%/}
url_template=${SAAS_REPO_URL_TEMPLATE:-'{gateway}/{repo}.git'}
work=$(mktemp -d "${TMPDIR:-/tmp}/gf-saas-tenants.XXXXXX")
lock_ref=refs/locks/saas-tenants
locked=()

redact() { sed -e "s/${CD_E2E_GITHUB_TOKEN}/***/g" -e "s/${basic}/***/g" -E -e 's/eyJ[A-Za-z0-9_.-]+/***/g'; }

# Direct git to GitHub: token passed via config header, never in the URL.
gh_git() {
  GIT_TERMINAL_PROMPT=0 GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0=http.https://github.com/.extraheader \
    GIT_CONFIG_VALUE_0="Authorization: basic $basic" \
    git -c user.name='GitFacet CD' -c user.email=cd@gitfacet.test -c commit.gpgsign=false "$@"
}
# Git via gateway, with the tenant's Git token (Clerk JWT).
gw_git() { # <jwt> <git args...>
  local jwt=$1
  shift
  GIT_TERMINAL_PROMPT=0 GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0="http.${gateway}/.extraheader" \
    GIT_CONFIG_VALUE_0="Authorization: Bearer $jwt" \
    git -c user.name='E2E Tenant' -c user.email=e2e@gitfacet.test -c commit.gpgsign=false "$@"
}
gh_url() { echo "https://github.com/$(declare_repo "$1").git"; }
gw_url() { local r; r=$(declare_repo "$1"); local u=${url_template//\{gateway\}/$gateway}; echo "${u//\{repo\}/$r}"; }
remote_main() { gh_git ls-remote "$(gh_url "$1")" refs/heads/main | cut -f1; }

acquire_lock() { # <tenant>: ref created only if absent
  local t=$1
  if gh_git -C "$work/seed-$t" push -q --force-with-lease="$lock_ref:" "$(gh_url "$t")" "HEAD:$lock_ref" 2>/dev/null; then
    locked+=("$t")
    return 0
  fi
  echo "run-saas-tenants: lock $lock_ref already held on $(declare_repo "$t")" >&2
  return 1
}
release_lock() {
  local t
  for t in ${locked[@]+"${locked[@]}"}; do
    gh_git push -q "$(gh_url "$t")" ":$lock_ref" 2>/dev/null || true
  done
  locked=()
}

build_seed() { # <tenant>: initial tree + marker commit, with fixed timestamps
  local t=$1
  local dir=$work/seed-$t
  rm -rf "$dir"
  bash "$seed" "$dir" >/dev/null
  mkdir -p "$dir/tenant"
  printf '# Tenant %s\n\n%s\n' "$t" "$(marker_of "$t")" >"$dir/direction/locataire.md"
  # Grants name an identity of .org/users.yaml, never an email: add the test account there. One
  # invalid rules file makes the gateway refuse the whole repository (503).
  printf '  %s:\n    email: %s\n' "$(identity_of "$t")" "$(email_of "$t")" >>"$dir/.org/users.yaml"
  printf 'version: 2\ngrants:\n  %s: write\n' "$(identity_of "$t")" >"$dir/tenant/.permissions"
  printf 'Workspace for tenant %s.\n' "$t" >"$dir/tenant/README.md"
  git -C "$dir" add -A
  GIT_AUTHOR_DATE=2026-01-01T09:00:00Z GIT_COMMITTER_DATE=2026-01-01T09:00:00Z \
    git -C "$dir" -c user.name='GitFacet CD' -c user.email=cd@gitfacet.test -c commit.gpgsign=false \
    -c core.autocrlf=false commit -q -m "seed: tenant $t"
}

reset_remote() { # <tenant>
  local t=$1 ref
  local dir=$work/seed-$t
  gh_git -C "$dir" push -q --force "$(gh_url "$t")" HEAD:refs/heads/main
  while read -r _ ref; do
    case $ref in refs/heads/main | "$lock_ref") ;; refs/heads/* | refs/tags/*) gh_git push -q "$(gh_url "$t")" ":$ref" ;; esac
  done < <(gh_git ls-remote "$(gh_url "$t")")
  [[ $(remote_main "$t") == "$(git -C "$dir" rev-parse HEAD)" ]] || { echo "run-saas-tenants: reset of $t not observed" >&2; return 1; }
}

cleanup() {
  release_lock
  if [[ ${KEEP:-0} != 1 ]]; then rm -rf "$work"; fi
}
trap cleanup EXIT

for t in "${tenants[@]}"; do build_seed "$t"; done
for t in "${tenants[@]}"; do acquire_lock "$t"; done
for t in "${tenants[@]}"; do reset_remote "$t"; done
if ((reset_only)); then
  echo "run-saas-tenants: repos reset, locks released"
  exit 0
fi

passed=0 failed=0
run_case() { # <label> <fn> [args]
  local label=$1
  shift
  if "$@" >"$work/case.log" 2>&1; then
    echo "OK     $label"; passed=$((passed + 1))
  else
    echo "FAIL   $label"; redact <"$work/case.log" | sed 's/^/       /' | tail -n 20; failed=$((failed + 1))
  fi
}

declare_jwt() { # <tenant> -> file containing the token (never printed)
  local t=$1 uid
  uid=$(jq -r --arg t "$t" '.[$t] // empty' <<<"$E2E_USER_IDS")
  [[ -n $uid ]] || { echo "run-saas-tenants: no account for $t in E2E_USER_IDS" >&2; return 1; }
  CLERK_SECRET_KEY=$CLERK_SECRET_KEY "$root/infra/scripts/clerk-mint-git-token.sh" "$uid" "$template" >"$work/jwt-$t"
  chmod 600 "$work/jwt-$t"
}
jwt() { cat "$work/jwt-$1"; }

case_clone_own() {
  local t=$1 o dir=$work/clone-$1 objects=$work/objects-$1
  o=$(other_of "$t")
  rm -rf "$dir"
  # run_case calls this function in an `if`, which disables `set -e`: every step returns explicitly.
  gw_git "$(jwt "$t")" clone -q "$(gw_url "$t")" "$dir" || return 1
  [[ -f $dir/README.md ]] || { echo "README.md missing from clone"; return 1; }
  [[ ! -e $dir/rh ]] || { echo "rh/ present in clone"; return 1; }
  # Through a file, not a pipe: with pipefail, `grep -q` exiting on the first match kills git by
  # SIGPIPE and the leak would be reported as absent.
  git -C "$dir" cat-file --batch-all-objects --batch >"$objects" || { echo "clone objects unreadable"; return 1; }
  if grep -aFq "$(marker_of "$o")" "$objects"; then echo "marker of $o found in clone objects"; return 1; fi
}

case_other_denied() {
  local t=$1 o hdr code
  o=$(other_of "$t")
  hdr=$(mktemp)
  chmod 600 "$hdr"
  printf 'Authorization: Bearer %s\n' "$(jwt "$t")" > "$hdr"
  code=$(curl -sS -o /dev/null -w '%{http_code}' -H "@$hdr" \
    "$(gw_url "$o")/info/refs?service=git-upload-pack") || code=000
  rm -f "$hdr"
  [[ $code == 403 || $code == 404 ]] || { echo "reading $o's repo: HTTP $code"; return 1; }
  local out
  if out=$(gw_git "$(jwt "$t")" ls-remote "$(gw_url "$o")" 2>&1); then echo "ls-remote of $o accepted"; return 1; fi
  ! grep -Eq '^[0-9a-f]{40}' <<<"$out"
}

case_push_allowed() {
  local t=$1 dir=$work/clone-$1 sha
  printf 'allowed push %s\n' "$(date -u +%FT%TZ)" >"$dir/tenant/push-ok.md"
  git -C "$dir" add tenant/push-ok.md
  git -C "$dir" -c user.name='E2E Tenant' -c user.email="$(email_of "$t")" -c commit.gpgsign=false commit -q -m "e2e: allowed push ($t)"
  gw_git "$(jwt "$t")" -C "$dir" push -q origin HEAD:main
  sha=$(git -C "$dir" rev-parse HEAD)
  # The gateway rewrites filtered commits: verify content directly on GitHub.
  local direct=$work/direct-$t
  rm -rf "$direct"
  gh_git clone -q "$(gh_url "$t")" "$direct"
  [[ -f $direct/tenant/push-ok.md ]] && [[ -n $sha ]]
}

case_push_refused() {
  local t=$1 dir=$work/clone-$1 before
  before=$(remote_main "$t")
  mkdir -p "$dir/direction"
  printf 'intruder\n' >"$dir/direction/intrus.md"
  git -C "$dir" add direction/intrus.md
  git -C "$dir" -c user.name='E2E Tenant' -c user.email="$(email_of "$t")" -c commit.gpgsign=false commit -q -m "e2e: forbidden push ($t)"
  if gw_git "$(jwt "$t")" -C "$dir" push -q origin HEAD:main 2>&1; then echo "forbidden push accepted"; return 1; fi
  git -C "$dir" reset -q --hard HEAD~1
  [[ $(remote_main "$t") == "$before" ]]
}

case_push_other_refused() {
  local t=$1 o dir=$work/clone-$1 before
  o=$(other_of "$t")
  before=$(remote_main "$o")
  if gw_git "$(jwt "$t")" -C "$dir" push -q "$(gw_url "$o")" HEAD:refs/heads/main 2>&1; then echo "push to $o accepted"; return 1; fi
  [[ $(remote_main "$o") == "$before" ]]
}

for t in "${tenants[@]}"; do run_case "Git token for $t" declare_jwt "$t"; done
for t in "${tenants[@]}"; do
  run_case "$t clones own repo (filtered view, no other tenant's marker)" case_clone_own "$t"
  run_case "$t cannot read the other tenant's repo" case_other_denied "$t"
  run_case "$t: allowed push, verified on GitHub" case_push_allowed "$t"
  run_case "$t: forbidden push denied, GitHub unchanged" case_push_refused "$t"
  run_case "$t: push to other tenant denied" case_push_other_refused "$t"
done

echo "saas-tenants: $passed OK, $failed FAIL"
((failed == 0))
