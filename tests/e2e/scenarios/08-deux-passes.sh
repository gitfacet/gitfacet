#!/usr/bin/env bash
# Two reads per request, at the same commit: HEAD H is read once, rules are loaded at H
# (pinned URL @H), and the served view is at H (pinned URL @H). A commit that adds a file AND
# closes its folder is never served under the old rules.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 08 "MUST HOLD" "Commit adding a secret AND restricting the folder: never served with old rules, even when cloning immediately"
env_ensure
reset_depot

# claire's rules (reads rh/) are cached in memory, her view has been advertised and cloned.
run git clone -q "$(gw_url claire)" "$WORK/avant"
must "before S: claire clones and reads rh/" "0 present" "$RC $([ -e "$WORK/avant/rh/politique-rh.md" ] && echo present || echo absent)"
H0="$(up_git rev-parse main)"

# Single commit S: rh/ restricted to @rh-directors AND new secret file inside rh/.
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-RH-PERMS'
write "$SEED_DIR/rh/layoffs.md" "Confidential plan MARQUEUR-SECRET-S"
S="$(advance 20 "rh: restricted to directors + plan MSG-CACHE-S" "Carole Petit")"
say "H0 = $H0; S = $S"

# Immediately: fresh clones, fetch of existing clone, ls-remote, over v2 and v0, repeatedly.
fuites=""
for i in 1 2 3; do
  for v in 2 0; do
    d="$WORK/c$i-v$v"
    git -c protocol.version=$v clone -q "$(gw_url claire)" "$d" >/dev/null 2>&1
    l="$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|layoffs')"
    [ -n "$l" ] && fuites="$fuites clone$i/v$v:${l% }"
  done
done
must "6 clones right after S (v2 and v0): nothing from S received (content, path, message)" "" "$fuites"
must "those clones no longer receive rh/ (rules at S applied to view at S)" "absent" \
  "$([ -e "$WORK/c1-v2/rh/politique-rh.md" ] || [ -e "$WORK/c1-v0/rh/politique-rh.md" ] && echo present || echo absent)"
run git -C "$WORK/avant" fetch origin
must "existing clone: git fetch right after S, nothing from S received" "" \
  "$(list_markers "$WORK/avant" 'MARQUEUR-SECRET-S|MSG-CACHE-S|layoffs')"
say "existing clone fetch: $(grep1 'forced|main|fatal')"

# Every request forwarded to facet-engine is pinned, and the filter matches rules at that same commit:
# at S, claire's filter excludes rh/.
logS="$(gw_logs | grep 'user=claire ' | grep "head=$S")"
must "claire requests at commit S: all use filter from S rules (rh/ excluded)" "filter=:/:exclude[::rh]" \
  "$(printf '%s\n' "$logS" | grep ' fetch' | grep -o 'filter=[^ ]*' | sort -u | tr '\n' ' ' | sed 's/ $//')"
must "no claire request at commit S uses H0 filter" "0" \
  "$(f0="$(gw_logs | grep 'user=claire ' | grep "head=$H0" | grep -o 'filter=[^ ]*' | head -1)"; printf '%s\n' "$logS" | grep -cF -- "$f0" || true)"
say "claire filter at H0: $(gw_logs | grep 'user=claire ' | grep "head=$H0" | grep -o 'filter=[^ ]*' | head -1)"
say "claire filter at S : $(printf '%s\n' "$logS" | grep -o 'filter=[^ ]*' | head -1)"

# carole (@rh-directors) does receive the secret from S: content exists and view is up to date.
run git clone -q "$(gw_url carole)" "$WORK/carole"
must "carole (@rh-directors): receives rh/layoffs.md from S" "Confidential plan MARQUEUR-SECRET-S" \
  "$(cat "$WORK/carole/rh/layoffs.md" 2>&1)"
finish
