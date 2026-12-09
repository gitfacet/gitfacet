#!/usr/bin/env bash
# run-saas-tenants.sh [--reset-only]
#
# Test à deux locataires de la préproduction SaaS (cd-saas.yml, travail e2e-staging) :
#   1. remise à zéro par push forcé de gitfacet/e2e-tenant-a et gitfacet/e2e-tenant-b, avec
#      l'arbre de départ de tests/e2e/live/seed.sh et un marqueur propre à chaque locataire ;
#   2. jeton Git de chaque compte de test (infra/scripts/clerk-mint-git-token.sh) ;
#   3. chaque locataire clone son dépôt en vue filtrée ; aucun ne lit ni n'écrit le dépôt de
#      l'autre (403/404, jamais de contenu) ; un push autorisé et un push refusé chez chacun,
#      vérifiés sur GitHub directement ; aucun marqueur de l'autre dans ce qui est reçu.
#
# Entrées : GATEWAY_URL, CLERK_SECRET_KEY (instance de test), CD_E2E_GITHUB_TOKEN,
#   E2E_USER_IDS (JSON {"tenant-a": "user_…", "tenant-b": "user_…"}, sortie e2e_user_ids de
#   la racine staging), E2E_ORG_IDS (facultatif, journal seulement),
#   CLERK_GIT_JWT_TEMPLATE (défaut git-acl-staging), SAAS_TENANTS_REQUIRED=1 (échec au lieu
#   de SKIP si une entrée manque ; posé par cd-saas.yml).
# Sans ces entrées : SKIP, code 0. --reset-only : remise à zéro et libération du verrou.
#
# Points à confirmer à la première exécution réelle : la forme des adresses de dépôt de la
# passerelle SaaS (SAAS_REPO_URL_TEMPLATE) et la façon de nommer un compte dans .permissions
# (SAAS_PERMISSION_SUBJECT, défaut : adresse électronique du compte de test).
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
reset_only=0
case ${1:-} in
  '') ;;
  --reset-only) reset_only=1 ;;
  *) echo "usage : run-saas-tenants.sh [--reset-only]" >&2; exit 64 ;;
esac

tenants=(tenant-a tenant-b)
declare_repo() { echo "gitfacet/e2e-$1"; }
email_of() { case $1 in tenant-a) echo e2e-a@gitfacet.test ;; tenant-b) echo e2e-b@gitfacet.test ;; esac; }
marker_of() { case $1 in tenant-a) echo MARQUEUR_LOCATAIRE_A_31c9 ;; tenant-b) echo MARQUEUR_LOCATAIRE_B_8e04 ;; esac; }
other_of() { case $1 in tenant-a) echo tenant-b ;; tenant-b) echo tenant-a ;; esac; }

missing=()
[[ -n ${CD_E2E_GITHUB_TOKEN:-} ]] || missing+=(CD_E2E_GITHUB_TOKEN)
if ((!reset_only)); then
  for v in GATEWAY_URL CLERK_SECRET_KEY E2E_USER_IDS; do [[ -n ${!v:-} ]] || missing+=("$v"); done
fi
if ((${#missing[@]} > 0)); then
  if [[ ${SAAS_TENANTS_REQUIRED:-0} == 1 ]]; then
    echo "run-saas-tenants : entrées manquantes : ${missing[*]}" >&2
    exit 2
  fi
  echo "SKIP run-saas-tenants : entrées live absentes (${missing[*]})"
  exit 0
fi

seed=$root/tests/e2e/live/seed.sh
if [[ ! -f $seed ]]; then
  echo "run-saas-tenants : $seed introuvable (fourni par le lot cd-e2e-live)" >&2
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

# git direct vers GitHub : le jeton passe par un en-tête de configuration, jamais par l'adresse.
gh_git() {
  GIT_TERMINAL_PROMPT=0 GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0=http.https://github.com/.extraheader \
    GIT_CONFIG_VALUE_0="Authorization: basic $basic" \
    git -c user.name='GitFacet CD' -c user.email=cd@gitfacet.test -c commit.gpgsign=false "$@"
}
# git par la passerelle, avec le jeton Git (JWT Clerk) du locataire.
gw_git() { # <jwt> <arguments git…>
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

acquire_lock() { # <locataire> : référence créée seulement si absente
  local t=$1
  if gh_git -C "$work/seed-$t" push -q --force-with-lease="$lock_ref:" "$(gh_url "$t")" "HEAD:$lock_ref" 2>/dev/null; then
    locked+=("$t")
    return 0
  fi
  echo "run-saas-tenants : verrou $lock_ref déjà pris sur $(declare_repo "$t")" >&2
  return 1
}
release_lock() {
  local t
  for t in ${locked[@]+"${locked[@]}"}; do
    gh_git push -q "$(gh_url "$t")" ":$lock_ref" 2>/dev/null || true
  done
  locked=()
}

build_seed() { # <locataire> : arbre de départ + commit du marqueur, à dates fixes
  local t=$1
  local dir=$work/seed-$t
  rm -rf "$dir"
  bash "$seed" "$dir" >/dev/null
  mkdir -p "$dir/tenant"
  printf '# Locataire %s\n\n%s\n' "$t" "$(marker_of "$t")" >"$dir/direction/locataire.md"
  printf '"%s": write\n' "${SAAS_PERMISSION_SUBJECT:-$(email_of "$t")}" >"$dir/tenant/.permissions"
  printf 'Espace du locataire %s.\n' "$t" >"$dir/tenant/README.md"
  git -C "$dir" add -A
  GIT_AUTHOR_DATE=2026-01-01T09:00:00Z GIT_COMMITTER_DATE=2026-01-01T09:00:00Z \
    git -C "$dir" -c user.name='GitFacet CD' -c user.email=cd@gitfacet.test -c commit.gpgsign=false \
    -c core.autocrlf=false commit -q -m "seed: locataire $t"
}

reset_remote() { # <locataire>
  local t=$1 ref
  local dir=$work/seed-$t
  gh_git -C "$dir" push -q --force "$(gh_url "$t")" HEAD:refs/heads/main
  while read -r _ ref; do
    case $ref in refs/heads/main | "$lock_ref") ;; refs/heads/* | refs/tags/*) gh_git push -q "$(gh_url "$t")" ":$ref" ;; esac
  done < <(gh_git ls-remote "$(gh_url "$t")")
  [[ $(remote_main "$t") == "$(git -C "$dir" rev-parse HEAD)" ]] || { echo "run-saas-tenants : remise à zéro de $t non constatée" >&2; return 1; }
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
  echo "run-saas-tenants : dépôts remis à zéro, verrous libérés"
  exit 0
fi

passed=0 failed=0
run_case() { # <libellé> <fonction> [arguments]
  local label=$1
  shift
  if "$@" >"$work/case.log" 2>&1; then
    echo "OK     $label"; passed=$((passed + 1))
  else
    echo "ÉCHEC  $label"; redact <"$work/case.log" | sed 's/^/       /' | tail -n 20; failed=$((failed + 1))
  fi
}

declare_jwt() { # <locataire> -> fichier contenant le jeton (jamais affiché)
  local t=$1 uid
  uid=$(jq -r --arg t "$t" '.[$t] // empty' <<<"$E2E_USER_IDS")
  [[ -n $uid ]] || { echo "run-saas-tenants : pas de compte pour $t dans E2E_USER_IDS" >&2; return 1; }
  CLERK_SECRET_KEY=$CLERK_SECRET_KEY "$root/infra/scripts/clerk-mint-git-token.sh" "$uid" "$template" >"$work/jwt-$t"
  chmod 600 "$work/jwt-$t"
}
jwt() { cat "$work/jwt-$1"; }

case_clone_own() {
  local t=$1 o dir=$work/clone-$1
  o=$(other_of "$t")
  rm -rf "$dir"
  gw_git "$(jwt "$t")" clone -q "$(gw_url "$t")" "$dir"
  [[ -f $dir/README.md ]]
  [[ ! -e $dir/rh ]]
  ! git -C "$dir" rev-list --objects --all | git -C "$dir" cat-file --batch 2>/dev/null | grep -aq "$(marker_of "$o")"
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
  [[ $code == 403 || $code == 404 ]] || { echo "lecture du dépôt de $o : HTTP $code"; return 1; }
  local out
  if out=$(gw_git "$(jwt "$t")" ls-remote "$(gw_url "$o")" 2>&1); then echo "ls-remote de $o accepté"; return 1; fi
  ! grep -Eq '^[0-9a-f]{40}' <<<"$out"
}

case_push_allowed() {
  local t=$1 dir=$work/clone-$1 sha
  printf 'push autorisé %s\n' "$(date -u +%FT%TZ)" >"$dir/tenant/push-ok.md"
  git -C "$dir" add tenant/push-ok.md
  git -C "$dir" -c user.name='E2E Tenant' -c user.email="$(email_of "$t")" -c commit.gpgsign=false commit -q -m "e2e: push autorisé ($t)"
  gw_git "$(jwt "$t")" -C "$dir" push -q origin HEAD:main
  sha=$(git -C "$dir" rev-parse HEAD)
  # La passerelle réécrit les commits filtrés : on vérifie le contenu sur GitHub directement.
  local direct=$work/direct-$t
  rm -rf "$direct"
  gh_git clone -q "$(gh_url "$t")" "$direct"
  [[ -f $direct/tenant/push-ok.md ]] && [[ -n $sha ]]
}

case_push_refused() {
  local t=$1 dir=$work/clone-$1 before
  before=$(remote_main "$t")
  mkdir -p "$dir/direction"
  printf 'intrus\n' >"$dir/direction/intrus.md"
  git -C "$dir" add direction/intrus.md
  git -C "$dir" -c user.name='E2E Tenant' -c user.email="$(email_of "$t")" -c commit.gpgsign=false commit -q -m "e2e: push interdit ($t)"
  if gw_git "$(jwt "$t")" -C "$dir" push -q origin HEAD:main 2>&1; then echo "push interdit accepté"; return 1; fi
  git -C "$dir" reset -q --hard HEAD~1
  [[ $(remote_main "$t") == "$before" ]]
}

case_push_other_refused() {
  local t=$1 o dir=$work/clone-$1 before
  o=$(other_of "$t")
  before=$(remote_main "$o")
  if gw_git "$(jwt "$t")" -C "$dir" push -q "$(gw_url "$o")" HEAD:refs/heads/main 2>&1; then echo "push chez $o accepté"; return 1; fi
  [[ $(remote_main "$o") == "$before" ]]
}

for t in "${tenants[@]}"; do run_case "jeton Git de $t" declare_jwt "$t"; done
for t in "${tenants[@]}"; do
  run_case "$t clone son dépôt (vue filtrée, sans marqueur de l'autre)" case_clone_own "$t"
  run_case "$t ne lit pas le dépôt de l'autre" case_other_denied "$t"
  run_case "$t : push autorisé, constaté sur GitHub" case_push_allowed "$t"
  run_case "$t : push interdit refusé, GitHub inchangé" case_push_refused "$t"
  run_case "$t : push chez l'autre refusé" case_push_other_refused "$t"
done

echo "saas-tenants : $passed OK, $failed ÉCHEC"
((failed == 0))
