#!/usr/bin/env bash
# Contrôle en réel de la passerelle SaaS (lot B, #15) : reprend M01, M02 et M03 du banc
# hermétique (tests/e2e/run-multitenant-e2e.sh) contre une instance déployée, avec de vrais
# jetons d'identité et les dépôts privés gitfacet/e2e-tenant-a et gitfacet/e2e-tenant-b.
#
# Variables (toutes trois obligatoires, sinon SKIP et code 0) :
#   GITFACET_LIVE_URL       adresse de la passerelle, ex. https://git-staging.gitfacet.com
#   GITFACET_LIVE_TOKEN_A   jeton d'identité d'une personne membre de l'organisation A seulement
#   GITFACET_LIVE_TOKEN_B   jeton d'identité d'une personne membre de l'organisation B seulement
# Facultatives :
#   GITFACET_LIVE_REPO_A    défaut gitfacet/e2e-tenant-a
#   GITFACET_LIVE_REPO_B    défaut gitfacet/e2e-tenant-b
#   GITFACET_LIVE_LOGIN_A, GITFACET_LIVE_LOGIN_B
#                           nom d'utilisateur Basic (défaut gfct, ignoré par la passerelle OIDC ;
#                           sert à rejouer ce script contre le banc identity-dev, où il est
#                           l'identité : user_alice, user_bob)
#
# Les jetons ne passent jamais en argument d'une commande ni dans une adresse : ils sont écrits
# dans des fichiers netrc privés (mode 0600) d'un dossier temporaire, lus par curl
# (--netrc-file) et par git (HOME de chaque personne), et effacés à la fin.
set -u -o pipefail

if [ -z "${GITFACET_LIVE_URL:-}" ] || [ -z "${GITFACET_LIVE_TOKEN_A:-}" ] \
  || [ -z "${GITFACET_LIVE_TOKEN_B:-}" ]; then
  echo "SKIP : GITFACET_LIVE_URL, GITFACET_LIVE_TOKEN_A et GITFACET_LIVE_TOKEN_B requises pour le contrôle en réel"
  exit 0
fi

for bin in git curl python3; do
  command -v "$bin" >/dev/null 2>&1 || { echo "contrôle en réel : $bin introuvable" >&2; exit 1; }
done

BASE="${GITFACET_LIVE_URL%/}"
REPO_A="${GITFACET_LIVE_REPO_A:-gitfacet/e2e-tenant-a}"
REPO_B="${GITFACET_LIVE_REPO_B:-gitfacet/e2e-tenant-b}"
MISSING="gitfacet/nexiste-pas-$(python3 -c 'import secrets; print(secrets.token_hex(6))')"
case "$BASE" in
  https://*) ;;
  http://127.0.0.1* | http://localhost*) ;;
  *) echo "contrôle en réel : GITFACET_LIVE_URL doit être en https" >&2; exit 1 ;;
esac
HOST="$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.urlsplit(sys.argv[1]).hostname)' "$BASE")"

umask 077
TMP="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-live.XXXXXX")"

trap 'rm -rf "$TMP"' EXIT

# netrc <personne> <nom d'utilisateur> <jeton> : dossier personnel de la personne, avec son
# netrc. Le jeton est le mot de passe Basic.
netrc() {
  mkdir -p "$TMP/$1"
  printf 'machine %s\nlogin %s\npassword %s\n' "$HOST" "$2" "$3" >"$TMP/$1/.netrc"
  chmod 0600 "$TMP/$1/.netrc"
}
netrc a "${GITFACET_LIVE_LOGIN_A:-gfct}" "$GITFACET_LIVE_TOKEN_A"
netrc b "${GITFACET_LIVE_LOGIN_B:-gfct}" "$GITFACET_LIVE_TOKEN_B"
mkdir -p "$TMP/anon"
: >"$TMP/anon/.netrc"

export GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false SSH_ASKPASS=/bin/false
export GIT_CONFIG_GLOBAL="$TMP/gitconfig"
printf '[init]\n\tdefaultBranch = main\n[credential]\n\thelper =\n' >"$GIT_CONFIG_GLOBAL"

PASSED=""
FAILED=""
pass() { echo "  OK    $1 : $2"; PASSED="$PASSED $1"; }
fail() { echo "  ÉCHEC $1 : $2" >&2; FAILED="$FAILED $1"; }

# probe <sortie> <a|b|anon> <chemin> : code HTTP ; en-têtes stables (sans date ni
# identifiants de requête de l'hébergeur) et corps dans <sortie>.head et <sortie>.body.
probe() {
  local out="$1" who="$2" path="$3" code
  code="$(curl -sS --netrc-file "$TMP/$who/.netrc" -m 30 -D "$out.raw" -o "$out.body" \
    -w '%{http_code}' "$BASE$path")"
  tr -d '\r' <"$out.raw" | grep -viE '^(date|x-railway-[a-z-]*|x-request-id|server-timing|via|cf-[a-z-]*|age|report-to|nel):' \
    | LC_ALL=C sort >"$out.head"
  echo "$code"
}
refs() { printf '/%s.git/info/refs?service=git-upload-pack' "$1"; }

echo "Contrôle en réel de $BASE"

# M01 — chaque personne clone le dépôt de son organisation.
m01_ok=1
for pair in "a $REPO_A" "b $REPO_B"; do
  who="${pair%% *}" repo="${pair#* }"
  if HOME="$TMP/$who" git clone -q "$BASE/$repo.git" "$TMP/clone-$who" >"$TMP/clone-$who.log" 2>&1 \
    && [ -n "$(git -C "$TMP/clone-$who" rev-parse --verify -q HEAD)" ]; then
    echo "    $who → $repo : $(git -C "$TMP/clone-$who" ls-files | wc -l | tr -d ' ') fichier(s)"
  else
    m01_ok=0
    echo "    $who → $repo : échec" >&2
    tail -3 "$TMP/clone-$who.log" >&2
  fi
done
if [ "$m01_ok" = 1 ] && [ "$(git -C "$TMP/clone-a" rev-parse HEAD)" != "$(git -C "$TMP/clone-b" rev-parse HEAD)" ]; then
  pass M01 "A clone $REPO_A, B clone $REPO_B"
else
  fail M01 "clone en échec ou contenus identiques"
fi

# M02 — A demande le dépôt de B, puis un dépôt inexistant : 404 identiques.
c1="$(probe "$TMP/m02-b" a "$(refs "$REPO_B")")"
c2="$(probe "$TMP/m02-x" a "$(refs "$MISSING")")"
if [ "$c1" = 404 ] && [ "$c2" = 404 ] && cmp -s "$TMP/m02-b.head" "$TMP/m02-x.head" \
  && cmp -s "$TMP/m02-b.body" "$TMP/m02-x.body"; then
  pass M02 "404 identiques pour le dépôt de B et pour un dépôt inexistant"
else
  fail M02 "codes $c1/$c2"
  diff "$TMP/m02-b.head" "$TMP/m02-x.head" >&2
fi

# M03 — sans identifiants : 401 identiques.
c1="$(probe "$TMP/m03-a" anon "$(refs "$REPO_A")")"
c2="$(probe "$TMP/m03-x" anon "$(refs "$MISSING")")"
if [ "$c1" = 401 ] && [ "$c2" = 401 ] && cmp -s "$TMP/m03-a.head" "$TMP/m03-x.head" \
  && cmp -s "$TMP/m03-a.body" "$TMP/m03-x.body"; then
  pass M03 "401 identiques sans identifiants"
else
  fail M03 "codes $c1/$c2"
  diff "$TMP/m03-a.head" "$TMP/m03-x.head" >&2
fi

if [ -z "$FAILED" ]; then
  echo "Contrôle en réel : M01, M02 et M03 réussis."
  exit 0
fi
echo "Contrôle en réel : échecs :$FAILED" >&2
exit 1
