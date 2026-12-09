#!/usr/bin/env bash
# Banc de bout en bout sur le vrai GitHub : l'image construite depuis le dossier distribuable,
# lancée comme en production devant https://github.com/gitfacet/git-acl-cd-e2e, filtre les
# lectures et n'écrit dans GitHub que ce qui est permis. Identités : faux fournisseur OIDC local
# (tests/e2e/oidc/mock-idp.py) et vrai binaire `gfct`.
#
# Usage :
#   tests/e2e/run-cd-live-github.sh               exécution complète (L1a à L6)
#   tests/e2e/run-cd-live-github.sh --reset-only  remise à zéro du dépôt de test et libération du verrou
#
# Entrées (environnement) :
#   CD_E2E_GITHUB_TOKEN  obligatoire : jeton à droits d'écriture sur le dépôt de test
#   CD_E2E_REPO          défaut gitfacet/git-acl-cd-e2e
#   GITACL_IMAGE         défaut git-acl-release:live (image déjà construite)
#   GFCT_BIN             défaut : `gfct` du PATH, sinon cli/target/release/gfct
#   CD_E2E_PORT          défaut 18080 (port de la passerelle, réseau de l'hôte)
#   CD_E2E_RUN_ID        identifiant porté par le verrou (défaut : exécution GitHub ou poste)
#   KEEP=1               garder le conteneur et les dossiers de travail
#   CD_E2E_REMOTE_URL    (essai local seulement) dépôt nu à la place de GitHub pour --reset-only
#
# Le jeton n'apparaît ni dans une adresse ni dans une ligne de commande ; toute la sortie de ce
# script et tous ses journaux passent par un filtre qui remplace jetons et JWT par ***.
# Spécification : docs/design/infra-iac-cicd-blueprint.md §5, docs/design/opus-infra-package.md §6.4.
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

# --- 1. Garde et masquage ----------------------------------------------------------------
if [ -z "${CD_E2E_GITHUB_TOKEN:-}" ]; then
  echo "run-cd-live-github : CD_E2E_GITHUB_TOKEN est vide ; banc impossible (un test sauté laisserait passer le déploiement)" >&2
  exit 2
fi
CD_E2E_TOKEN_B64="$(printf 'x-access-token:%s' "$CD_E2E_GITHUB_TOKEN" | base64 | tr -d '\r\n')"
export CD_E2E_GITHUB_TOKEN CD_E2E_TOKEN_B64
if [ -n "${GITHUB_ACTIONS:-}" ]; then
  # Avant le filtre : GitHub doit recevoir les valeurs brutes pour les masquer.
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
RUN_ID="${RUN_ID:-local-$(hostname -s 2>/dev/null || echo poste)}"
LOCK_REF=refs/locks/cd-e2e-live
LOCK_STALE_SECS=2700 # 45 minutes
LOCK_WAIT_SECS="${CD_E2E_LOCK_WAIT_SECS:-600}"
SEED_SHA="$(tr -d '[:space:]' <"$LIVE/SEED_SHA")"
GFCT_BIN="${GFCT_BIN:-}"
export CD_E2E_REPO WORK GW

# shellcheck source=tests/e2e/live/lib.sh
source "$LIVE/lib.sh"

for bin in git curl python3 base64; do
  command -v "$bin" >/dev/null || { echo "prérequis manquant : $bin" >&2; exit 2; }
done

mkdir -p "$WORK"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/cd-live.XXXXXX")"

# Git isolé de la configuration du poste.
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

# Toute la sortie passe par le filtre.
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
    if [ -z "${KEEP:-}" ]; then docker rm -f "$CONTAINER" >/dev/null 2>&1; fi
  fi
  if [ -n "$IDP_PID" ]; then
    kill "$IDP_PID" 2>/dev/null
    wait "$IDP_PID" 2>/dev/null
  fi
  if [ -n "$LOCK_HELD" ]; then release_lock; fi
  if [ -z "${KEEP:-}" ]; then
    # Les dossiers gfct contiennent des jetons : jamais laissés derrière (ni publiés).
    rm -rf "$WORK"/gf-* "$WORK/c" "$WORK/idp"
  fi
  rm -rf "$SCRATCH"
  exec 1>&3 2>&4
  wait "$REDACT_PID" 2>/dev/null
  exit "$rc"
}
trap cleanup EXIT

# --- 3. Verrou dans le dépôt de test ------------------------------------------------------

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
    # Création seulement si la référence n'existe pas.
    if gh_git -C "$repo" push -q "--force-with-lease=$LOCK_REF:" "$(gh_url)" "$LOCK_SHA:$LOCK_REF" 2>/dev/null; then
      LOCK_HELD=1
      log "verrou $LOCK_REF pris (run=$RUN_ID)"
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
          log "verrou $LOCK_REF repris (détenteur précédent : ${owner:-inconnu})"
          return 0
        fi
      fi
      log "verrou tenu par ${owner:-inconnu} ; attente…"
    elif [ -z "$current" ]; then
      log "prise du verrou refusée sans verrou existant ; nouvel essai…"
    fi
    if [ "$(date +%s)" -gt "$deadline" ]; then
      die "verrou $LOCK_REF toujours tenu après ${LOCK_WAIT_SECS} s"
    fi
    sleep 15
  done
}

release_lock() {
  local repo
  repo="$(lock_repo)"
  if gh_git -C "$repo" push -q "--force-with-lease=$LOCK_REF:$LOCK_SHA" "$(gh_url)" ":$LOCK_REF" 2>/dev/null; then
    log "verrou $LOCK_REF libéré"
  else
    log "verrou $LOCK_REF : rien à libérer (déjà repris ou supprimé)"
  fi
  LOCK_HELD=""
}

# --- 4. Remise à zéro déterministe ---------------------------------------------------------

SEED_DIR="$SCRATCH/seed"

reset_remote() {
  local refs=() ref
  # 1. Arbre de départ, commit à identifiant fixe (seed.sh compare à SEED_SHA).
  rm -rf "$SEED_DIR"
  bash "$LIVE/seed.sh" "$SEED_DIR" >/dev/null || die "seed.sh : commit différent de SEED_SHA"
  # 2. main := SEED_SHA.
  gh_git -C "$SEED_DIR" push -q --force "$(gh_url)" "$SEED_SHA:refs/heads/main" ||
    die "remise à zéro : push --force de main refusé"
  # 3. Toute autre branche ou étiquette supprimée (le verrou et les refs/pull/* exceptés).
  while read -r ref; do
    case "$ref" in
      HEAD | refs/heads/main | "$LOCK_REF" | refs/pull/* | *'^{}') ;;
      *) refs+=(":$ref") ;;
    esac
  done < <(gh_git ls-remote "$(gh_url)" | awk '{print $2}')
  if [ "${#refs[@]}" -gt 0 ]; then
    log "suppression de ${#refs[@]} référence(s) distante(s)"
    gh_git -C "$SEED_DIR" push -q "$(gh_url)" "${refs[@]}" || die "remise à zéro : suppression refusée"
  fi
  # 4. Relecture.
  [ "$(gh_head main)" = "$SEED_SHA" ] || die "remise à zéro : main ne vaut pas SEED_SHA"
  log "dépôt de test remis à zéro sur $SEED_SHA"
}

if [ "$MODE" = reset ]; then
  acquire_lock
  reset_remote
  release_lock
  exit 0
fi

# --- 5. Mise en place ----------------------------------------------------------------------

for bin in docker openssl; do
  command -v "$bin" >/dev/null || die "prérequis manquant : $bin"
done
if [ -z "$GFCT_BIN" ]; then GFCT_BIN="$(command -v gfct || true)"; fi
if [ -z "$GFCT_BIN" ]; then GFCT_BIN="$REPO_ROOT/cli/target/release/gfct"; fi
[ -x "$GFCT_BIN" ] || die "gfct introuvable (GFCT_BIN, PATH ou cli/target/release/gfct)"
docker image inspect "$GITACL_IMAGE" >/dev/null 2>&1 || die "image $GITACL_IMAGE absente"

rm -rf "${WORK:?}"/*
: >"$WORK/client-output.log"

acquire_lock
reset_remote

log "faux fournisseur d'identité…"
mkdir -p "$WORK/idp"
python3 "$HERE/oidc/mock-idp.py" serve "$WORK/idp" "$WORK/idp/ready.json" >"$WORK/idp.log" 2>&1 &
IDP_PID=$!
for _ in $(seq 1 100); do
  [ -s "$WORK/idp/ready.json" ] && break
  sleep 0.1
done
[ -s "$WORK/idp/ready.json" ] || die "faux fournisseur pas prêt"
ISSUER="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["issuer"])' "$WORK/idp/ready.json")"
CA_CERT="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["ca_cert"])' "$WORK/idp/ready.json")"

log "fichiers de confiance (autorités publiques + autorité de test)…"
host_bundle=""
for f in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/cert.pem; do
  if [ -s "$f" ]; then host_bundle="$f"; break; fi
done
if [ -z "$host_bundle" ]; then
  host_bundle="$(python3 -c 'import ssl; print(ssl.get_default_verify_paths().cafile or "")')"
fi
[ -s "$host_bundle" ] || die "fichier d'autorités du poste introuvable"
TRUST_HOST="$WORK/trust-host.pem"
cat "$host_bundle" "$CA_CERT" >"$TRUST_HOST"
cid="$(docker create "$GITACL_IMAGE")"
docker cp -L "$cid:/etc/ssl/certs/ca-certificates.crt" "$WORK/container-ca.crt" >/dev/null ||
  { docker rm -f "$cid" >/dev/null; die "autorités du conteneur introuvables"; }
docker rm -f "$cid" >/dev/null
TRUST_CONTAINER="$WORK/trust-container.pem"
cat "$WORK/container-ca.crt" "$CA_CERT" >"$TRUST_CONTAINER"
chmod 644 "$TRUST_CONTAINER"

log "conteneur $GITACL_IMAGE devant github.com/$CD_E2E_REPO…"
CONTAINER="cd-e2e-live-$$"
GITHUB_TOKEN="$CD_E2E_GITHUB_TOKEN" docker run -d --name "$CONTAINER" --network host \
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
  die "passerelle pas prête après 90 s"
fi

log "connexions gfct (alice, bob, etienne)…"
for id in alice bob etienne; do
  GF_CONFIG_DIR="$WORK/gf-$id" SSL_CERT_FILE="$TRUST_HOST" \
    BROWSER="$LIVE/fake-browser.sh" FAKE_BROWSER_USER="$id" FAKE_BROWSER_CA="$CA_CERT" \
    "$GFCT_BIN" auth login --url "$GW" --yes --skip-git-config ||
    die "gfct auth login $id"
  # T-CLI-01 : dossier 0700, hosts.json 0600.
  python3 - "$WORK/gf-$id" <<'PY' || die "droits du dossier gfct"
import os, stat, sys
d = sys.argv[1]
dm = stat.S_IMODE(os.stat(d).st_mode)
fm = stat.S_IMODE(os.stat(os.path.join(d, "hosts.json")).st_mode)
assert (dm, fm) == (0o700, 0o600), f"{oct(dm)} {oct(fm)}"
PY
done

# Objets cachés : ceux du commit de départ (complétés par L4b).
HIDDEN_OIDS="$(git -C "$SEED_DIR" rev-parse HEAD:direction HEAD:direction/strategie.md \
  HEAD:rh HEAD:rh/confidentiel HEAD:rh/confidentiel/salaires.md | tr '\n' ' ')"
mkdir -p "$WORK/c"

# --- 6. Scénarios --------------------------------------------------------------------------

# Clone neuf par la passerelle : <identité> <nom> → chemin dans CLONE.
CLONE=""
fresh_clone() {
  CLONE="$WORK/c/$1-$2"
  rm -rf "$CLONE"
  gw_git "$1" clone -q "$(gw_url)" "$CLONE" || { fail "clone $1 : $(tail -n 3 <<<"$GW_OUT")"; return 1; }
}

commit_all() { # <dossier> <identité> <message>
  git -C "$1" add -A &&
    git -C "$1" -c user.name="$2 CD" -c user.email="$2@externe.example" commit -q -m "$3"
}

# Clone administrateur direct depuis GitHub (jeton).
ADMIN=""
admin_clone() {
  ADMIN="$WORK/c/admin-$1"
  rm -rf "$ADMIN"
  gh_git clone -q "$(gh_url)" "$ADMIN" || { fail "clone administrateur direct"; return 1; }
}

case_l1a() {
  fresh_clone alice l1 || return 1
  if [ ! -f "$CLONE/dev/notes.md" ] || [ ! -f "$CLONE/README.md" ]; then
    fail "dev/notes.md ou README.md absent"
    return 1
  fi
  assert_hidden_absent "$CLONE"
}

case_l1b() {
  local d="$WORK/c/alice-l1" oid
  [ -d "$d" ] || { fail "clone L1a absent"; return 1; }
  for oid in $HIDDEN_OIDS; do
    if gw_git alice -C "$d" fetch -q origin "$oid"; then
      fail "fetch de l'objet caché $oid accepté"
      return 1
    fi
  done
  assert_hidden_absent "$d"
}

case_l1c() {
  fresh_clone bob l1 || return 1
  [ -f "$CLONE/dev/notes.md" ] || { fail "bob : dev/notes.md absent"; return 1; }
  assert_hidden_absent "$CLONE" || return 1
  fresh_clone etienne l1 || return 1
  if ! grep -q MARQUEUR_DIRECTION_7f3a "$CLONE/direction/strategie.md" 2>/dev/null ||
    ! grep -q MARQUEUR_SALAIRES_42 "$CLONE/rh/confidentiel/salaires.md" 2>/dev/null; then
    fail "etienne (administrateur) ne voit pas direction/ et rh/"
    return 1
  fi
}

case_l2a() {
  local rc=0
  fresh_clone alice l2a || return 1
  mkdir -p "$CLONE/direction"
  printf 'intrus\n' >"$CLONE/direction/intrus.md"
  commit_all "$CLONE" alice "L2a: intrusion dans direction/" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

case_l2b() {
  local rc=0
  fresh_clone bob l2b || return 1
  printf 'modification de bob\n' >>"$CLONE/README.md"
  commit_all "$CLONE" bob "L2b: bob modifie README.md" || return 1
  gw_git bob -C "$CLONE" push origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

case_l2c() {
  local rc=0
  fresh_clone alice l2c || return 1
  printf 'branche\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "L2c: autre branche" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:refs/heads/autre || rc=$?
  assert_refused "$rc" || return 1
  if [ -n "$(gh_head autre)" ]; then
    fail "branche autre créée sur GitHub"
    return 1
  fi
  assert_github_main "$SEED_SHA"
}

case_l2d() {
  local rc=0
  fresh_clone alice l2d || return 1
  printf 'version: 2\ngrants:\n  "@all": write\n' >"$CLONE/dev/.permissions"
  commit_all "$CLONE" alice "L2d: élargit dev/.permissions" || return 1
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
    commit -q --amend -m "L2e: réécriture de l'historique" || return 1
  gw_git alice -C "$CLONE" push --force origin HEAD:main || rc=$?
  assert_refused "$rc" && assert_github_main "$SEED_SHA"
}

L3_MSGS=("L3: crée dev/cd-live.md" "L3: modifie dev/notes.md" "L3: supprime dev/a-supprimer.md")

case_l3() {
  local p want got
  fresh_clone alice l3 || return 1
  printf 'Créé par cd-e2e-live\n' >"$CLONE/dev/cd-live.md"
  commit_all "$CLONE" alice "${L3_MSGS[0]}" || return 1
  printf 'Ajout L3\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "${L3_MSGS[1]}" || return 1
  git -C "$CLONE" rm -q dev/a-supprimer.md || return 1
  commit_all "$CLONE" alice "${L3_MSGS[2]}" || return 1
  if ! gw_git alice -C "$CLONE" push origin HEAD:main; then
    fail "push L3 refusé : $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  admin_clone l3 || return 1
  if ! git -C "$ADMIN" merge-base --is-ancestor "$SEED_SHA" HEAD; then
    fail "SEED_SHA n'est plus ancêtre de main"
    return 1
  fi
  got="$(git -C "$ADMIN" rev-list --count "$SEED_SHA..HEAD")"
  [ "$got" = 3 ] || { fail "$got commits au-dessus de SEED_SHA au lieu de 3"; return 1; }
  want="$(printf 'alice CD|alice@externe.example|%s\n' "${L3_MSGS[@]}")"
  got="$(git -C "$ADMIN" log --reverse --format='%an|%ae|%s' "$SEED_SHA..HEAD")"
  [ "$got" = "$want" ] || { fail "auteurs ou messages : $got"; return 1; }
  if ! diff -q "$CLONE/dev/cd-live.md" "$ADMIN/dev/cd-live.md" >/dev/null ||
    ! diff -q "$CLONE/dev/notes.md" "$ADMIN/dev/notes.md" >/dev/null ||
    [ -e "$ADMIN/dev/a-supprimer.md" ]; then
    fail "fichiers de dev/ non conformes sur GitHub"
    return 1
  fi
  for p in direction rh .org .permissions; do
    if [ "$(git -C "$ADMIN" rev-parse "HEAD:$p")" != "$(git -C "$ADMIN" rev-parse "$SEED_SHA:$p")" ]; then
      fail "$p modifié sur GitHub par le push d'alice"
      return 1
    fi
  done
}

L4A_MSG="L4a: note d'alice après commit administrateur"

case_l4a() {
  local rc=0 admin_sha head
  fresh_clone alice l4a || return 1
  admin_clone l4a || return 1
  printf 'Modification administrateur L4a\n' >>"$ADMIN/README.md"
  git -C "$ADMIN" -c user.name="GitFacet Admin" -c user.email=admin@gitfacet.test \
    commit -qam "L4a: commit administrateur direct" || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "push administrateur direct"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"

  printf 'Ajout L4a\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "$L4A_MSG" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  if [ "$rc" -eq 0 ]; then
    fail "push d'une branche en retard accepté"
    return 1
  fi
  assert_github_main "$admin_sha" || return 1

  if ! gw_git alice -C "$CLONE" pull -q --rebase origin main; then
    fail "pull --rebase : $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  if ! gw_git alice -C "$CLONE" push origin HEAD:main; then
    fail "push après rebase refusé : $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
  gh_git -C "$ADMIN" fetch -q origin main || return 1
  head="$(git -C "$ADMIN" rev-parse FETCH_HEAD)"
  if ! git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" "$head"; then
    fail "commit administrateur perdu"
    return 1
  fi
  if ! git -C "$ADMIN" log --format=%s "$head" | grep -qxF "$L4A_MSG"; then
    fail "commit d'alice absent de l'historique GitHub"
    return 1
  fi
}

case_l4b() {
  local rc=0 admin_sha admin_dir head
  fresh_clone alice l4b || return 1
  admin_clone l4b || return 1
  printf 'Révision administrateur L4b\n' >>"$ADMIN/direction/strategie.md"
  git -C "$ADMIN" -c user.name="GitFacet Admin" -c user.email=admin@gitfacet.test \
    commit -qam "L4b: commit administrateur dans direction/" || return 1
  gh_git -C "$ADMIN" push -q origin HEAD:main || { fail "push administrateur direct"; return 1; }
  admin_sha="$(git -C "$ADMIN" rev-parse HEAD)"
  admin_dir="$(git -C "$ADMIN" rev-parse HEAD:direction)"
  HIDDEN_OIDS="$HIDDEN_OIDS $admin_dir $(git -C "$ADMIN" rev-parse HEAD:direction/strategie.md)"

  printf 'Ajout L4b\n' >>"$CLONE/dev/notes.md"
  commit_all "$CLONE" alice "L4b: note d'alice" || return 1
  gw_git alice -C "$CLONE" push origin HEAD:main || rc=$?
  log "L4b : push d'alice $([ "$rc" -eq 0 ] && echo accepté || echo "refusé (code $rc)")"

  gh_git -C "$ADMIN" fetch -q origin main || return 1
  head="$(git -C "$ADMIN" rev-parse FETCH_HEAD)"
  if ! git -C "$ADMIN" merge-base --is-ancestor "$admin_sha" "$head"; then
    fail "commit administrateur perdu"
    return 1
  fi
  if [ "$(git -C "$ADMIN" rev-parse "$head:direction")" != "$admin_dir" ]; then
    fail "direction/ sur GitHub différent du commit administrateur"
    return 1
  fi
}

case_l5() {
  local id msgs m
  for id in alice bob; do
    fresh_clone "$id" l5 || return 1
    [ -f "$CLONE/dev/cd-live.md" ] || { fail "$id : dev/cd-live.md (L3) absent"; return 1; }
    msgs="$(git -C "$CLONE" log --format=%s)"
    for m in "${L3_MSGS[@]}" "$L4A_MSG"; do
      grep -qxF "$m" <<<"$msgs" || { fail "$id : commit « $m » absent"; return 1; }
    done
    assert_hidden_absent "$CLONE" || return 1
  done
}

case_l6() {
  local d hits=0
  for d in "$WORK"/c/alice-* "$WORK"/c/bob-*; do
    [ -d "$d/.git" ] || continue
    if git -C "$d" cat-file --batch-all-objects --batch 2>/dev/null |
      grep -aqE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42'; then
      fail "marqueur trouvé dans les objets de $d"
      hits=1
    fi
    if grep -rqaE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42' --exclude-dir=.git "$d"; then
      fail "marqueur trouvé dans l'arbre de $d"
      hits=1
    fi
  done
  if grep -aqE 'MARQUEUR_DIRECTION_7f3a|MARQUEUR_SALAIRES_42' "$WORK/client-output.log"; then
    fail "marqueur trouvé dans la sortie de la passerelle vue par le client"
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

run_case "L1a alice clone filtré" case_l1a
run_case "L1b alice ne peut obtenir les objets cachés" case_l1b
run_case "L1c bob même vue, etienne voit tout" case_l1c
run_case "L2a écriture dans direction/ refusée" case_l2a
run_case "L2b bob sans droit d'écriture refusé" case_l2b
run_case "L2c autre branche refusée" case_l2c
run_case "L2d fichier de droits refusé" case_l2d
run_case "L2e suppression et push forcé refusés" case_l2e
run_case "L3 trois commits acceptés, dossiers cachés intacts" case_l3
run_case "L4a branche en retard refusée puis acceptée après rebase" case_l4a
run_case "L4b commit administrateur caché préservé" case_l4b
run_case "L5 reclones : commits visibles, dossiers cachés absents" case_l5
run_case "L6 aucun marqueur reçu par alice ni bob" case_l6

echo
echo "cd-live : $PASS/$((PASS + FAIL)) scénarios OK"
[ "$FAIL" -eq 0 ]
