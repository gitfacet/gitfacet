#!/usr/bin/env bash
# Service token: a gateway in front of josh-proxy enforces its own credentials upstream.
. "$(dirname "$0")/../lib/common.sh"
scenario 10 "MUST HOLD + OBS" "A gateway authenticates, enforces the filter, and swaps credentials for the upstream service token"
env_ensure
# Password-protected upstream (svc account). Gateway: gateway/nginx.conf.
setup_standard_upstream s10 private
say "upstream: /private/s10.git (svc password); gateway: alice -> ::dev/, bob -> ::rh/"

gw() { echo "http://$1@127.0.0.1:${GW_PORT}/brain.git"; }

run git clone -q "$(gw alice:mdp-alice)" "$WORK/alice"
must "alice clones through gateway" 0 "$RC"
must "alice sees her exact view (dev/)" "dev/choix-tech.md" \
  "$(git -C "$WORK/alice" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"
run git clone -q "$(gw bob:mdp-bob)" "$WORK/bob"
must "bob sees his exact view (rh/)" "rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" \
  "$(git -C "$WORK/bob" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//')"

run git clone -q "$(gw alice:wrong)" "$WORK/x1"
must "wrong password: denied" "denied" "$([ "$RC" != 0 ] && echo denied || echo accepted)"
run git clone -q "$(gw mallory:mdp-mallory)" "$WORK/x2"
must "authenticated user with no assigned filter: denied" "denied" "$([ "$RC" != 0 ] && echo denied || echo accepted)"
run git clone -q "http://alice:mdp-alice@127.0.0.1:${GW_PORT}/brain.git:/.git" "$WORK/x3"
must "alice tries to pick her own filter in URL (:/ = all): denied" "denied" "$([ "$RC" != 0 ] && echo denied || echo accepted)"

# Alice pushes: josh relays the header set by the gateway (service token) to upstream.
write "$WORK/alice/dev/note.md" "Alice's note"
reset_tick 100; client_commit "$WORK/alice" "alice: note" "Alice Martin" >/dev/null
run git -C "$WORK/alice" push origin HEAD:main
must "alice push via gateway accepted" 0 "$RC"
must "alice's commit is upstream" "alice: note" "$(up_git private s10 log -1 --format=%s main)"
# git http-backend records the authenticated HTTP user (REMOTE_USER) in the reflog.
must "upstream received push under the service account identity" "svc" \
  "$(up_git private s10 reflog -1 --format=%gn main)"

# Direct access without gateway: client does not have the upstream token.
run git clone -q "$(view_url s10 '::dev/' private)" "$WORK/x4"
must "direct josh-proxy without credentials: denied (josh relays missing auth)" "denied" \
  "$([ "$RC" != 0 ] && echo denied || echo accepted)"
run git clone -q "http://alice:mdp-alice@127.0.0.1:${JOSH_PORT}/private/s10.git::dev/.git" "$WORK/x5"
must "direct josh-proxy with alice's gateway password: denied by upstream" "denied" \
  "$([ "$RC" != 0 ] && echo denied || echo accepted)"
obs "client response when upstream rejects credentials" "Authentication failed" \
  "$(printf '%s' "$OUT" | grep -oE 'Authentication failed|error: [0-9]+' | head -1)"
finish
