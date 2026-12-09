#!/usr/bin/env bash
# Test de bout en bout : passerelle git-acl + josh-proxy + etdej/git-acl-demo (public).
#
# Prérequis : josh-proxy lancé et joignable, par exemple :
#   josh-proxy --remote=https://github.com --local=/tmp/josh-cache --port 8000
# Puis, depuis server/ :
#   ./tests/e2e.sh
set -euo pipefail

JOSH_URL=${JOSH_URL:-http://127.0.0.1:8000}
PORT=${PORT:-18080}
REPO=etdej/git-acl-demo
HERE=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'kill $GW_PID 2>/dev/null || true; rm -rf "$WORK"' EXIT

curl -fsS -o /dev/null "$JOSH_URL/$REPO.git/info/refs?service=git-upload-pack" \
  || { echo "josh-proxy injoignable sur $JOSH_URL"; exit 1; }

(cd "$HERE" && cargo build -q -p git-acl-gateway)
GITACL_LISTEN=127.0.0.1:$PORT GITACL_JOSH_URL=$JOSH_URL GITACL_REPO=$REPO \
  GITACL_STATE_DIR=$WORK/state RUST_LOG=${RUST_LOG:-warn} \
  "$HERE/target/debug/git-acl-gateway" &
GW_PID=$!
for _ in $(seq 50); do curl -fs -o /dev/null "http://127.0.0.1:$PORT/ready" && break; sleep 0.2; done

BASE=http://127.0.0.1:$PORT/$REPO.git
FAIL=0
ok()   { echo "  ok   $*"; }
ko()   { echo "  FAIL $*"; FAIL=1; }

# check <user> "<chemins visibles>" "<chemins cachés>"
check() {
  local user=$1 want=$2 hidden=$3 dir=$WORK/$1
  echo "== $user"
  if ! GIT_TERMINAL_PROMPT=0 git clone -q "http://$user:x@127.0.0.1:$PORT/$REPO.git" "$dir" 2>"$WORK/err"; then
    ko "clone : $(cat "$WORK/err")"; return
  fi
  local files history
  files=$(git -C "$dir" ls-files)
  history=$(git -C "$dir" log --all --format= --name-only)
  for p in $want; do grep -qx "$p" <<<"$files" && ok "voit $p" || ko "devrait voir $p"; done
  for p in $hidden; do
    grep -q "^$p" <<<"$files" && ko "voit $p (caché)" || ok "ne voit pas $p"
    grep -q "^$p" <<<"$history" && ko "$p présent dans l'historique" || true
  done
}

check etienne "direction/strategie-2027.md users/bob/notes.md rh/confidentiel/enquete-interne.md" ""
check alice   "dev/stack.md users/alice/notes.md direction/annonce-reorg.md rh/politique-rh.md" \
              "direction/strategie-2027.md direction/.permissions rh/grille-salaires.md rh/confidentiel/ users/bob/"
check bob     "dev/stack.md users/bob/notes.md rh/politique-rh.md" \
              "direction/ rh/grille-salaires.md rh/confidentiel/ users/alice/"
check carole  "rh/grille-salaires.md rh/confidentiel/enquete-interne.md" \
              "direction/ users/"
check claire  "rh/politique-rh.md rh/.permissions company-brain/SKILL.md" \
              "direction/ rh/grille-salaires.md rh/confidentiel/ users/"
check julien  "direction/annonce-reorg.md dev/stack.md" \
              "direction/strategie-2027.md direction/.permissions rh/grille-salaires.md rh/confidentiel/ users/"

echo "== refus"
code() { curl -s -o /dev/null -w "%{http_code}" "$@"; }
[ "$(code "$BASE/info/refs?service=git-upload-pack")" = 401 ] && ok "sans auth → 401" || ko "sans auth"
[ "$(code -u mallory:x "$BASE/info/refs?service=git-upload-pack")" = 403 ] && ok "inconnu → 403" || ko "inconnu"
[ "$(code -u claire:x "$BASE/info/refs?service=git-receive-pack")" = 403 ] && ok "push → 403" || ko "push"
[ "$(code -u claire:x "http://127.0.0.1:$PORT/$REPO.git:/.git/info/refs?service=git-upload-pack")" = 404 ] \
  && ok "filtre forgé → 404" || ko "filtre forgé"
(cd "$WORK/claire" && echo x >> rh/politique-rh.md && git commit -qam test && \
  ! GIT_TERMINAL_PROMPT=0 git push -q origin HEAD 2>/dev/null) && ok "git push refusé" || ko "git push accepté"

echo "== fetch incrémental"
GIT_TERMINAL_PROMPT=0 git -C "$WORK/bob" fetch -q && ok "fetch" || ko "fetch"

exit $FAIL
