#!/usr/bin/env bash
# Invalid permission file upstream: the gateway denies everything (503) without falling back to
# rules from an earlier commit, then recovers automatically when a commit fixes the file.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 03 "MUST HOLD" "Invalid permission file at HEAD: 503 for everyone, /ready 503, reason logged; automatic recovery after fix"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
must "before: claire reads rh/" 200 "$(code -u "$(basic_as claire)" "$U")"

# Single commit: claire is removed from rh/ (inherit: false without her) AND another permission
# file becomes invalid (unknown key).
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin'
write "$SEED_DIR/dev/.permissions" $'version: 2\ninherit: true\ngrants:\n  "@dev": write\ndeny:\n  bob: read'
INV="$(advance 20 "rh: restricted; dev: invalid file" "Etienne Durand")"
# Immediately, no delay: HEAD is checked on every request.
run git clone -q "$(gw_url claire)" "$WORK/claire"
must "claire clone immediately after invalid commit: refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo succeeded)"
must "nothing received" "absent" "$([ -e "$WORK/claire/rh/politique-rh.md" ] && echo present || echo absent)"
say "evidence: $(grep1 '503|error|fatal')"
must "info/refs: 503 for claire" 503 "$(code -u "$(basic_as claire)" "$U")"
must "info/refs: 503 for repository admin" 503 "$(code -u "$(basic_as etienne)" "$U")"
must "info/refs: 503 for unknown identity" 503 "$(code -u "$(basic_as mallory)" "$U")"
must "/ready: 503" 503 "$(code "$GATEWAY/ready")"
must "log: clear reason (commit, offending file)" "yes" \
  "$(gw_logs | grep -E 'invalid permission files at commit|fichiers de droits invalides au commit' | grep "$INV" | grep 'dev/.permissions' >/dev/null && echo yes || echo no)"
say "log: $(gw_logs | grep -m1 -E 'invalid permission files|fichiers de droits invalides' | sed 's/.*ERROR//' | cut -c1-220)"

# Gateway restarted cold while HEAD is invalid: same refusal.
gateway_restart
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"   # new published port
for _ in $(seq 1 60); do [ "$(code "$GATEWAY/ready")" != 000 ] && break; sleep 0.5; done
must "fresh gateway, invalid HEAD: 503 for claire" 503 "$(code -u "$(basic_as claire)" "$U")"
must "fresh gateway, invalid HEAD: 503 for repository admin" 503 "$(code -u "$(basic_as etienne)" "$U")"
must "fresh gateway: /ready 503" 503 "$(code "$GATEWAY/ready")"

# Fix upstream: service returns immediately with the previous commit's restriction applied.
write "$SEED_DIR/dev/.permissions" $'version: 2\ninherit: true\ngrants:\n  "@dev": write'
advance 21 "dev: fixed file" "Etienne Durand" >/dev/null
must "after fix: /ready 200" 200 "$(code "$GATEWAY/ready")"
must "after fix: claire served, restricted rh/ enforced" "200 absent" \
  "$(code -u "$(basic_as claire)" "$U") $(git clone -q "$(gw_url claire)" "$WORK/c2" 2>/dev/null; [ -e "$WORK/c2/rh/politique-rh.md" ] && echo present || echo absent)"
finish
