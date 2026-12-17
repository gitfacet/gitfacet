#!/usr/bin/env bash
# End-to-end test: git-acl gateway + hardened native-upstream + etdej/git-acl-demo (public).
#
# From server/:
#   ./tests/e2e.sh
# UPSTREAM_URL (default http://127.0.0.1:8000) must point to a native upstream fixture.
set -euo pipefail

UPSTREAM_URL=${UPSTREAM_URL:-http://127.0.0.1:8000}
PORT=${PORT:-18080}
REPO=etdej/git-acl-demo
HERE=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
GW_PID=
cleanup() {
  if [ -n "$GW_PID" ]; then kill "$GW_PID" 2>/dev/null || true; wait "$GW_PID" 2>/dev/null || true; fi
  rm -rf "$WORK"
}
trap cleanup EXIT

upstream_up() { curl -fsS -o /dev/null "$UPSTREAM_URL/$REPO.git/info/refs?service=git-upload-pack"; }
if ! upstream_up 2>/dev/null; then
  echo "native upstream unavailable on $UPSTREAM_URL" >&2
  exit 1
fi

(cd "$HERE" && cargo build -q -p git-acl-gateway)
IDENTITY_PROVIDER=dev GITACL_LISTEN=127.0.0.1:$PORT GITACL_UPSTREAM_URL=$UPSTREAM_URL GITACL_REPO=$REPO \
  GITACL_STATE_DIR=$WORK/state RUST_LOG=${RUST_LOG:-warn} \
  "$HERE/target/debug/git-acl-gateway" &
GW_PID=$!
for _ in $(seq 100); do curl -fs -o /dev/null "http://127.0.0.1:$PORT/ready" && break; sleep 0.2; done

BASE=http://127.0.0.1:$PORT/$REPO.git
FAIL=0
ok()   { echo "  ok   $*"; }
ko()   { echo "  FAIL $*"; FAIL=1; }

[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/ready")" = 200 ] \
  && ok "gateway ready (upstream verified hardened, valid rules)" || ko "gateway not ready"

# check <user> "<visible paths>" "<hidden paths>"
check() {
  local user=$1 want=$2 hidden=$3 dir=$WORK/$1
  echo "== $user"
  if ! GIT_TERMINAL_PROMPT=0 git clone -q "http://$user:x@127.0.0.1:$PORT/$REPO.git" "$dir" 2>"$WORK/err"; then
    ko "clone: $(cat "$WORK/err")"; return
  fi
  local files history
  files=$(git -C "$dir" ls-files)
  history=$(git -C "$dir" log --all --format= --name-only)
  for p in $want; do grep -qx "$p" <<<"$files" && ok "sees $p" || ko "should see $p"; done
  for p in $hidden; do
    grep -q "^$p" <<<"$files" && ko "sees $p (hidden)" || ok "does not see $p"
    grep -q "^$p" <<<"$history" && ko "$p present in history" || true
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

echo "== advertised refs"
for v in 0 2; do
  refs=$(GIT_TERMINAL_PROMPT=0 git -c protocol.version=$v ls-remote --symref "http://alice:x@127.0.0.1:$PORT/$REPO.git" | awk '$1 == "ref:" { print $2 "->" $3; next } { print $2 }' | tr '\n' ' ')
  [ "$refs" = "refs/heads/main->HEAD HEAD refs/heads/main " ] && ok "protocol v$v: HEAD → main and main only" || ko "protocol v$v: $refs"
done
[ "$(git -C "$WORK/alice" rev-parse --abbrev-ref HEAD)" = main ] && ok "checked-out branch: main" || ko "checked-out branch"

echo "== denials"
code() { curl -s -o /dev/null -w "%{http_code}" "$@"; }
[ "$(code "$BASE/info/refs?service=git-upload-pack")" = 401 ] && ok "no auth → 401" || ko "no auth"
[ "$(code -u mallory:x "$BASE/info/refs?service=git-upload-pack")" = 403 ] && ok "unknown → 403" || ko "unknown"
[ "$(code -u claire:x "$BASE/info/refs?service=git-receive-pack")" = 403 ] && ok "push → 403" || ko "push"
[ "$(code -u claire:x "http://127.0.0.1:$PORT/$REPO.git:/.git/info/refs?service=git-upload-pack")" = 404 ] \
  && ok "forged filter → 404" || ko "forged filter"
(cd "$WORK/claire" && echo x >> rh/politique-rh.md && git commit -qam test && \
  ! GIT_TERMINAL_PROMPT=0 git push -q origin HEAD 2>/dev/null) && ok "git push denied" || ko "git push accepted"

echo "== incremental fetch"
GIT_TERMINAL_PROMPT=0 git -C "$WORK/bob" fetch -q && ok "fetch" || ko "fetch"
GIT_TERMINAL_PROMPT=0 git -C "$WORK/bob" -c protocol.version=0 fetch -q && ok "fetch (protocol v0)" || ko "fetch v0"

exit $FAIL
