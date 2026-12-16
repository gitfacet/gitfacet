#!/usr/bin/env bash
# Exact sequence of HTTP calls during a clone, read from gateway and facet-engine logs.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 10 "MUST HOLD + OBS" "Clone sequence: client requests, gateway -> facet-engine requests (all pinned to the same HEAD), facet-engine -> upstream fetches"
env_ensure
reset_depot
jlog() { "${COMPOSE[@]}" logs --no-color --no-log-prefix facet-engine 2>/dev/null; }
# New commit: gateway has not yet read the rules for this HEAD.
write "$SEED_DIR/dev/sequence.md" "sequence"
H="$(advance 20 "dev: sequence" "Bob Leroy")"
g0="$(gw_logs | wc -l)"; j0="$(jlog | wc -l)"
run git -c protocol.version=2 clone -q "$(gw_url alice)" "$WORK/c"
must "alice clone" 0 "$RC"
sleep 1
G="$(gw_logs | tail -n +$((g0 + 1)))"; J="$(jlog | tail -n +$((j0 + 1)))"
say "gateway log:"
printf '%s\n' "$G" | grep -E 'fetch|rules' | sed -E 's/^[^ ]+ +//; s/^/      /'
paths="$(printf '%s\n' "$J" | grep -oE 'url.path="?[^ "]*' | sed -E 's/url.path="?//')"
# facet-engine repeats request fields on each log line: deduplicate consecutive identical pairs.
SEQ="$(printf '%s\n' "$J" | grep 'url.path' | grep -oE 'http\.request\.method="?[A-Z]+|url.path="?[^ "]*' | paste - - \
  | sed -E "s/http\.request\.method=\"?//; s/url\.path=\"?//; s/$H/<H>/g" | uniq)"
say "requests received by facet-engine, in order (method, path; <H> = tip of main):"
printf '%s\n' "$SEQ" | sed 's/^/      /'
nf="$(printf '%s\n' "$J" | grep -c 'fetch_refs_from_url: facet_engine: fetch_refs_from_url \[' || true)"
say "facet-engine -> upstream fetches during this clone: $nf"
must "every forwarded client request carries alice's filter and HEAD H" "0" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -vcE "user=alice head=$H filter=:" || true)"
must "facet-engine receives zero unpinned Git requests" "" \
  "$(printf '%s\n' "$paths" | grep -E '^/private/depot\.git' | grep -v "^/private/depot\.git@$H" || true)"
must "forwarded requests for clone (v2 client, served as v0: single negotiation)" "info/refs git-upload-pack" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -oE 'rest=[^ ]*' | sed 's/rest=//' | tr '\n' ' ' | sed 's/ $//')"
must "rules read once at pinned URL @H with permission-files filter" "1" \
  "$(printf '%s\n' "$SEQ" | grep '@<H>:\[::\*\*/.permissions' | grep -c 'info/refs' || true)"
obs "facet-engine GraphQL calls: twice, for advertisement only (HEAD, then rules history at H; upload-pack follows)" "2" \
  "$(printf '%s\n' "$SEQ" | grep -c 'graphql' || true)"
finish
