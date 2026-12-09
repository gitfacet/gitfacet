#!/usr/bin/env bash
# Aides partagées du banc tests/e2e/run-cd-live-github.sh (à charger par `source`).
#
# Variables attendues de l'appelant : CD_E2E_GITHUB_TOKEN, CD_E2E_REPO, WORK, GW (adresse de
# la passerelle), GFCT_BIN.
# shellcheck shell=bash

# --- Journaux ---------------------------------------------------------------------------

# Filtre ligne à ligne : remplace le jeton GitHub, sa forme base 64, tout jeton GitHub
# reconnaissable et tout JWT par ***. Les valeurs sont lues dans l'environnement, jamais en
# argument (elles n'apparaissent donc dans aucune ligne de commande).
redact() {
  python3 -u -c '
import os, re, sys
secrets = [s for s in (os.environ.get("CD_E2E_GITHUB_TOKEN", ""), os.environ.get("CD_E2E_TOKEN_B64", "")) if s]
patterns = re.compile(
    r"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*"
    r"|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}"
)
for line in sys.stdin:
    for s in secrets:
        line = line.replace(s, "***")
    sys.stdout.write(patterns.sub("***", line))
'
}

log() { printf '[cd-live] %s\n' "$*"; }
die() { printf '[cd-live] ERREUR : %s\n' "$*" >&2; exit 1; }

# --- Git direct vers GitHub (jeton administrateur du dépôt de test) ---------------------

# Le jeton passe par l'environnement (GIT_CONFIG_*), jamais dans l'adresse ni en argument.
gh_git() {
  GIT_TERMINAL_PROMPT=0 \
    GIT_CONFIG_COUNT=2 \
    GIT_CONFIG_KEY_0=http.https://github.com/.extraheader \
    GIT_CONFIG_VALUE_0="AUTHORIZATION: basic ${CD_E2E_TOKEN_B64}" \
    GIT_CONFIG_KEY_1=credential.helper \
    GIT_CONFIG_VALUE_1='' \
    git "$@"
}

# CD_E2E_REMOTE_URL : autre dépôt (essai local de la remise à zéro sur un dépôt nu).
gh_url() { printf '%s' "${CD_E2E_REMOTE_URL:-https://github.com/$CD_E2E_REPO.git}"; }

# Identifiant de `refs/heads/<branche>` sur GitHub (vide si absente).
gh_head() {
  gh_git ls-remote "$(gh_url)" "refs/heads/$1" | awk '{print $1}'
}

# --- Git par la passerelle, avec l'identité donnée --------------------------------------

# Toute la sortie vue par le client est ajoutée (filtrée) à client-output.log, que L6 fouille.
# Dernière sortie disponible dans GW_OUT ; code de retour de git conservé.
GW_OUT=""
gw_git() {
  local id="$1" rc=0
  shift
  GW_OUT="$(GF_CONFIG_DIR="$WORK/gf-$id" GIT_TERMINAL_PROMPT=0 \
    git -c credential.helper= \
    -c "credential.helper=!'$GFCT_BIN' auth git-credential" \
    -c user.name="$id CD" -c user.email="$id@externe.example" \
    "$@" 2>&1)" || rc=$?
  printf '### [%s] git %s (code %s)\n%s\n' "$id" "$*" "$rc" "$GW_OUT" | redact >>"$WORK/client-output.log"
  return "$rc"
}

gw_url() { printf '%s/%s.git' "$GW" "$CD_E2E_REPO"; }

# --- Contrôles ---------------------------------------------------------------------------

# fail <message> : affiche la cause et rend 1 (à utiliser par `fail … ; return 1`).
fail() { printf '      ✗ %s\n' "$*"; return 1; }

# Le clone <dossier> ne contient, nulle part dans son historique, ni les chemins ni les objets
# cachés (identifiants dans HIDDEN_OIDS).
assert_hidden_absent() {
  local d="$1" oid
  if [ -e "$d/direction" ] || [ -e "$d/rh" ]; then
    fail "$d : direction/ ou rh/ présent dans l'arbre"
    return 1
  fi
  if git -C "$d" log --all --name-only --format= | grep -Eq '^(direction|rh)/'; then
    fail "$d : direction/ ou rh/ dans git log --all"
    return 1
  fi
  local objects
  objects="$(git -C "$d" rev-list --objects --all)"
  for oid in $HIDDEN_OIDS; do
    if grep -q "^$oid" <<<"$objects"; then
      fail "$d : objet caché $oid dans rev-list --objects"
      return 1
    fi
    if git -C "$d" cat-file -e "$oid" 2>/dev/null; then
      fail "$d : objet caché $oid présent (cat-file -e)"
      return 1
    fi
  done
  return 0
}

# Tête de main sur GitHub égale à <attendu>.
assert_github_main() {
  local got
  got="$(gh_head main)"
  if [ "$got" != "$1" ]; then
    fail "GitHub main = ${got:-<absent>}, attendu $1"
    return 1
  fi
}

# Le dernier push par la passerelle a été refusé proprement.
assert_refused() {
  local rc="$1"
  if [ "$rc" -eq 0 ]; then
    fail "push accepté à tort"
    return 1
  fi
  if ! grep -q 'git-acl: refusé' <<<"$GW_OUT"; then
    fail "refus sans « git-acl: refusé » : $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
}
