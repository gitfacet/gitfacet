#!/usr/bin/env bash
# 32-packfile limit in josh's internal repo (/data/git/overlay): deterministic reproduction,
# then remediations applicable inside the same container.
. "$(dirname "$0")/../lib/common.sh"
scenario 19 "MUST HOLD + OBS" "Past 32 packs every push fails (yet lands upstream); live 'git repack -d --cruft' or container restart recovers"
env_ensure

jx() { "${COMPOSE[@]}" exec -T -u git josh "$@"; }
packs() { jx sh -c 'ls /data/git/overlay/objects/pack/ | grep -c "\.pack$"'; }
# Same repack josh itself runs with --gc (housekeeping.rs), plus two flags:
# - --cruft: objects in the internal repo are not referenced by any branch; they are kept
#   in a separate pack instead of being pruned.
# - GIT_ALTERNATE_OBJECT_DIRECTORIES + -l: josh only registers the mirror as an alternate
#   in memory. Without this, a repack during an active request occasionally fails
#   ("fatal: bad tree object", harmless) on temporary refs.
#   Measured: 1 failure in 89 without, 0 in 87 with, during 40 clones.
REPACK=(env GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects
  git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index -q)

josh_restart_clean
setup_standard_upstream s19
FA='::dev/'; FB=':exclude[::rh/private/]'
heads() { echo "$(git ls-remote "$(view_url s19 "$FA")" refs/heads/main | cut -f1) $(git ls-remote "$(view_url s19 "$FB")" refs/heads/main | cut -f1)"; }
obs "packs in internal repo after clean restart" "0" "$(packs)"
git clone -q "$(view_url s19 "$FA")" "$WORK/c"
N=0
push_once() { N=$((N + 1)); write "$WORK/c/dev/compteur.md" "push $N"
  reset_tick $((200 + N)); client_commit "$WORK/c" "bob: push $N" "Bob Leroy" >/dev/null
  run git -C "$WORK/c" push origin HEAD:main; }
fill() { # push until failure (at most 40); FILL = "<successful pushes> <packs at failure>"
  local k=0
  while [ $k -lt 40 ]; do push_once; [ "$RC" != 0 ] && break; k=$((k + 1)); done
  FILL="$k $(packs)"; FILL_RC="$RC"; FILL_OUT="$OUT"
  FILL_LANDED="$(up_git git s19 log -1 --format=%s main)"
  # Realign client to the view (the "rejected" push may already be there).
  git -C "$WORK/c" fetch -q origin && git -C "$WORK/c" reset -q --hard origin/main
}

# --- (a) Reproduction.
fill
obs "(a) successful pushes before failure, packs at failure (1 clone then 2 packs per push)" "16 34" "$FILL"
must "(a) past 32 packs push fails (slotmap 32)" "slotmap failure" \
  "$([ "$FILL_RC" != 0 ] && printf '%s' "$FILL_OUT" | grep -q 'slotmap turned out to be too small with 32 entries' && echo "slotmap failure" || echo "code $FILL_RC")"
say "evidence: $(printf '%s\n' "$FILL_OUT" | grep -m1 slotmap | sed 's/^[[:space:]]*//')"
obs "(a) push reported as failed to client still landed upstream" "yes: bob: push 17" \
  "$([ "$FILL_LANDED" = "bob: push $N" ] && echo "yes: $FILL_LANDED" || echo "no (upstream: $FILL_LANDED)")"
run git clone -q "$(view_url s19 "$FB")" "$WORK/x1"
obs "(a) clones keep working" "clone ok" "$([ "$RC" = 0 ] && echo "clone ok" || echo "clone failed")"

# --- (b) Remedy 1: live repack while clones are running.
h="$(heads)"
( ko=0; for k in $(seq 1 12); do
    git clone -q "$(view_url s19 ":[::dev/,::rh/,::company-brain/]:exclude[::rh/private/]")" "$WORK/bg$k" 2>/dev/null || ko=$((ko + 1))
    rm -rf "$WORK/bg$k"; done; echo "$ko" >"$WORK/bg-ko" ) &
bg=$!
rk=0; for k in 1 2 3 4 5; do jx "${REPACK[@]}" || rk=$((rk + 1)); done
wait "$bg"
say "(b) command: docker exec -u git <josh container> ${REPACK[*]}"
must "(b) live repack: 5 passes with 0 errors, 12 concurrent clones with 0 errors" "0 0" "$rk $(cat "$WORK/bg-ko")"
obs "(b) packs after repack" "1" "$(packs)"
must "(b) same view IDs before and after repack" "$h" "$(heads)"
push_once
must "(b) push works again" 0 "$RC"
fill
obs "(b) headroom restored: successful pushes before next failure" "15" "${FILL% *}"

# --- (c) Remedy 2: restart josh container (same filesystem).
# Image runs josh-proxy with --gc: repack runs on startup, then every 60 minutes
# (bin/josh-proxy.rs: i % 60 == 0, 60s sleep between ticks).
obs "(c) image already runs josh-proxy with --gc" "yes" \
  "$("${COMPOSE[@]}" exec -T josh ps -ef 2>/dev/null | grep -q '[j]osh-proxy --gc' && echo yes || echo no)"
h="$(heads)"
t0=$SECONDS
"${COMPOSE[@]}" restart -t 3 josh >/dev/null 2>&1; resolve_ports; wait_josh
git -C "$WORK/c" remote set-url origin "$(view_url s19 "$FA")"   # host port changes
say "(c) container restarted in $((SECONDS - t0))s"
for k in $(seq 1 15); do [ "$(packs)" -le 2 ] && break; sleep 1; done   # --gc runs in background
obs "(c) packs right after restart (--gc repack on startup)" "1" "$(packs)"
must "(c) same view IDs before and after restart" "$h" "$(heads)"
push_once
must "(c) push works again after restart" 0 "$RC"

# --- (d) What does NOT work.
"${COMPOSE[@]}" exec -T josh s6-svc -r /run/service/josh >/dev/null 2>&1
for k in $(seq 1 30); do [ -z "$("${COMPOSE[@]}" ps -q --status running josh 2>/dev/null)" ] && break; sleep 1; done
obs "(d) restarting only the josh-proxy process (s6-svc -r) inside container" "entire container stops" \
  "$([ -z "$("${COMPOSE[@]}" ps -q --status running josh 2>/dev/null)" ] && echo "entire container stops" || echo "container keeps running")"
"${COMPOSE[@]}" start josh >/dev/null 2>&1; resolve_ports; wait_josh
jx git -C /data/git/overlay repack -a -d -q
run git clone -q "$(view_url s19 "$FB")" "$WORK/x2"
obs "(d) naive live 'git repack -a -d' (without --cruft)" "corrupted internal repo: clone fails" \
  "$([ "$RC" != 0 ] && echo "corrupted internal repo: clone fails" || echo "clone ok")"
say "evidence: $(grep1 'Could not read|corruption')"
josh_restart_clean   # leave a healthy josh for following scenarios
finish
