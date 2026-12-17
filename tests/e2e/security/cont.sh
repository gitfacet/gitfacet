# shellcheck shell=bash
# CONT block — real execution of the hardened container (remediation-plan.md § 8.4).
#
# Image: SECURITY_IMAGE, otherwise built via dist/assemble.sh + docker build (git-acl-dist:security).
# Container "gitacl-sec" is started on demand by cont_up (exact command from § 8.4, entire /tmp
# mounted noexec); T-CONT-09 stops it and subsequent tests restart it.

CONT=gitacl-sec
CONT_LOG="$WORK/container.log"

cont_image() {
  if [ -n "${SECURITY_IMAGE:-}" ]; then return 0; fi
  SECURITY_IMAGE=git-acl-dist:security
  if [ -z "${SECURITY_IMAGE_BUILT:-}" ]; then
    echo "Building ${SECURITY_IMAGE}…"
    rm -rf "$WORK/dist"
    if ! "$REPO_ROOT/dist/assemble.sh" "$WORK/dist" >"$WORK/assemble.log" 2>&1 \
      || ! docker build -q -t "$SECURITY_IMAGE" "$WORK/dist" >"$WORK/build.log" 2>&1; then
      tail -20 "$WORK/assemble.log" "$WORK/build.log" >&2; return 1
    fi
    SECURITY_IMAGE_BUILT=1
  fi
}
# cont_save_logs: save container logs for T-FUITE-05.
cont_save_logs() { docker logs "$CONT" >>"$CONT_LOG" 2>&1; }
cont_running() { [ "$(docker inspect -f '{{.State.Running}}' "$CONT" 2>/dev/null)" = true ]; }
# cont_up: container ready; sets CONT_GW, CONT_URL, and CONT_READY_S (seconds until /ready).
cont_up() {
  if cont_running && [ -n "${CONT_GW:-}" ]; then return 0; fi
  cont_image || return 1
  if docker inspect "$CONT" >/dev/null 2>&1; then cont_save_logs; docker rm -f "$CONT" >/dev/null 2>&1; fi
  local t0=$SECONDS port i
  # Virtual tmpfs limit covers the #90 2 * size + 2 GiB free-space threshold on /tmp.
  docker run -d --name "$CONT" \
    --read-only \
    --tmpfs /tmp:rw,noexec,nosuid,nodev,size=3g,uid=2001,gid=2001,mode=0700 \
    --cap-drop=ALL \
    --security-opt=no-new-privileges:true \
    --user 2001:2001 \
    --pids-limit 256 --memory 4g \
    --network "${PROJECT}_default" \
    -p 127.0.0.1::8080 \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITACL_REPO=private/depot -e UPSTREAM_BACKEND=local-git \
    -e GITACL_CACHE_DIR=/tmp/git-acl -e GITACL_STATE_DIR=/tmp/git-acl -e GITACL_UPSTREAM_URL=http://upstream:80 \
    -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN="$MARK_CORE_TOKEN" \
    "$SECURITY_IMAGE" >/dev/null || return 1
  port="$(docker port "$CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
  CONT_GW="http://127.0.0.1:$port"; CONT_URL="$CONT_GW/private/depot.git"
  for i in $(seq 1 120); do
    [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$CONT_GW/ready")" = 200 ] && break
    cont_running || break
    sleep 0.5
  done
  CONT_READY_S=$((SECONDS - t0))
  [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$CONT_GW/ready")" = 200 ] || {
    echo "container not ready (${i} attempts):" >&2; docker logs "$CONT" 2>&1 | tail -20 >&2; return 1; }
}
cx() { docker exec "$CONT" "$@"; }
# with_cont <command…>: run a suite helper targeting the container.
with_cont() {
  local u="$URL" g="$GW"
  URL="$CONT_URL"; GW="$CONT_GW"
  "$@"
  URL="$u"; GW="$g"
}

sc_T_CONT_01() {
  cont_up || { ko "container startup"; return; }
  if [ "${CONT_READY_S:-0}" -lt 60 ]; then ok; else ko "/ready after ${CONT_READY_S}s (expected < 60s)"; fi
  local ro caps sec
  ro="$(docker inspect -f '{{.HostConfig.ReadonlyRootfs}}' "$CONT")"
  caps="$(docker inspect -f '{{json .HostConfig.CapDrop}}' "$CONT")"
  sec="$(docker inspect -f '{{json .HostConfig.SecurityOpt}}' "$CONT")"
  if [ "$ro" = true ]; then ok; else ko "ReadonlyRootfs=$ro"; fi
  case "$caps" in *ALL*) ok ;; *) ko "CapDrop=$caps" ;; esac
  case "$sec" in *no-new-privileges*) ok ;; *) ko "SecurityOpt=$sec" ;; esac
}
sc_T_CONT_02() {
  cont_up || { ko "container startup"; return; }
  local u cap nnp
  u="$(cx id -u | tr -d '\r')"
  cap="$(cx grep CapEff /proc/1/status | awk '{print $2}')"
  nnp="$(cx grep NoNewPrivs /proc/1/status | awk '{print $2}')"
  if [ "$u" = 2001 ]; then ok; else ko "id -u = $u"; fi
  if [ "$cap" = 0000000000000000 ]; then ok; else ko "CapEff = $cap"; fi
  if [ "$nnp" = 1 ]; then ok; else ko "NoNewPrivs = $nnp"; fi
}
sc_T_CONT_03() {
  cont_up || { ko "container startup"; return; }
  local f
  for f in /usr/local/bin/x /home/git/x /etc/x; do
    if cx touch "$f" 2>/dev/null; then ko "writable path: $f"; else ok; fi
  done
}
sc_T_CONT_04() {
  cont_up || { ko "container startup"; return; }
  local ports; ports="$(docker port "$CONT" | sed 's/ ->.*//' | sort -u | tr '\n' ' ')"
  if [ "$ports" = "8080/tcp " ]; then ok; else ko "published ports: $ports"; fi
  if compose exec -T upstream sh -c "wget -q -O /dev/null http://$CONT:18000/ 2>/dev/null"; then
    ko "facet-engine port 18000 is reachable"
  else
    ok
  fi
  local resp
  resp="$(compose exec -T upstream sh -c \
    "wget -S -q -O /dev/null 'http://$CONT:8080/private/depot.git/info/refs?service=git-upload-pack' 2>&1 || true")"
  case "$resp" in *" 401"*) ok ;; *) ko "unauthenticated facet-engine over network: no 401" "$resp" ;; esac
}
sc_T_CONT_05() {
  cont_up || { ko "container startup"; return; }
  with_cont clone alice a; expect_rc0 "clone alice (container)"
  with_cont clone claire c; expect_rc0 "clone claire (container)"
  with_cont sc_T_SHA_06
  # Accepted bob push in dev/: proves facet-engine works with /tmp mounted noexec.
  with_cont clone bob b2
  put b2 dev/container.md "written through container"; commit b2 "container"
  with_cont push bob b2
  if [ "$RC" -eq 0 ] && up_has dev/container.md; then ok; else ko "accepted bob push (container)" "$OUT"; fi
  put b2 rh/container.md "forbidden"; commit b2 "rh"
  local h; h="$(up_head)"
  with_cont push bob b2
  expect_rcfail "bob push in rh/ (container)"
  if [ "$(up_head)" = "$h" ]; then ok; else ko "denied push modified upstream"; fi
  # shellcheck disable=SC2034 # BASE: reference HEAD read by T-SHA-01 and T-PUSH-01
  BASE="$(up_head)"
  with_cont sc_T_SHA_01
  with_cont sc_T_PUSH_01
}
sc_T_CONT_06() {
  cont_up || { ko "container startup"; return; }
  local f; f="$(cx find / -xdev -type f -perm /6000 2>/dev/null)"
  if [ -z "$f" ]; then ok; else ko "setuid/setgid binaries: $f"; fi
}
sc_T_CONT_07() {
  cont_up || { ko "container startup"; return; }
  local u hc st i
  u="$(docker inspect --format '{{.Config.User}}' "$SECURITY_IMAGE")"
  hc="$(docker inspect --format '{{json .Config.Healthcheck}}' "$SECURITY_IMAGE")"
  if [ "$u" = 2001:2001 ]; then ok; else ko "image user: $u"; fi
  case "$hc" in *Test*) ok ;; *) ko "missing healthcheck: $hc" ;; esac
  for i in $(seq 1 60); do
    st="$(docker inspect -f '{{.State.Health.Status}}' "$CONT" 2>/dev/null)"
    [ "$st" = healthy ] && break; sleep 1
  done
  if [ "$st" = healthy ]; then ok; else ko "health status: $st"; fi
}
sc_T_CONT_08() {
  cont_up || { ko "container startup"; return; }
  local line d
  for d in /tmp/git-acl /tmp/git-acl/pushes; do
    line="$(cx ls -ldn "$d" 2>&1)"
    case "$line" in "drwx------ "*" 2001 "*) ok ;; *) ko "$d: $line" ;; esac
  done
}
sc_T_CONT_10() {
  cont_up || { ko "container startup"; return; }
  docker logs "$CONT" >"$WORK/cont10.log" 2>&1
  assert_no_marker "container log" "$WORK/cont10.log"
  if grep -q 'TRACE' "$WORK/cont10.log"; then ko "TRACE lines in log"; else ok; fi
  local startup; startup="$(grep '^entrypoint:' "$WORK/cont10.log" || true)"
  if grep -q '127\.0\.0\.1' <<<"$startup"; then
    ko "gateway startup line claims 127.0.0.1" "$startup"
  else ok; fi
}
sc_T_CONT_11() {
  local p
  for p in "" compose; do
    (cd "$REPO_ROOT/dist" && docker compose -f docker-compose.yml ${p:+--profile "$p"} config --format json) \
      >"$WORK/compose-$p.json" 2>"$WORK/compose-$p.err" || { ko "compose config ($p)" "$(cat "$WORK/compose-$p.err")"; continue; }
    local res
    res="$(python3 - "$WORK/compose-$p.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
bad = []
for name, s in d.get("services", {}).items():
    if s.get("read_only") is not True: bad.append(f"{name}: read_only")
    if s.get("cap_drop") != ["ALL"]: bad.append(f"{name}: cap_drop")
    if "no-new-privileges:true" not in (s.get("security_opt") or []): bad.append(f"{name}: no-new-privileges")
    if not any(str(t).startswith("/tmp:") or str(t) == "/tmp" for t in (s.get("tmpfs") or [])): bad.append(f"{name}: tmpfs /tmp")
    if not str(s.get("user", "")).replace(":", "").isdigit(): bad.append(f"{name}: user")
print(" ".join(bad) or "ok", len(d.get("services", {})))
PY
)"
    case "$res" in "ok "*) ok ;; *) ko "compose (profile '${p:-default}'): $res" ;; esac
  done
}
# Must remain last in block: stops the container (restarted on demand afterward).
sc_T_CONT_09() {
  cont_up || { ko "container startup"; return; }
  g alice clone -q "$CONT_URL" "$WORK/c/$SC/stop" >/dev/null 2>&1 &
  local cl=$! t0 dt rc since
  sleep 0.3
  since="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  t0="$(now_ms)"
  docker stop -t 10 "$CONT" >/dev/null
  dt=$(($(now_ms) - t0))
  wait "$cl" 2>/dev/null
  rc="$(docker inspect -f '{{.State.ExitCode}}' "$CONT")"
  if [ "$dt" -lt 10000 ]; then ok; else ko "stopped in ${dt} ms (expected < 10s)"; fi
  case "$rc" in 0|143) ok ;; *) ko "exit code $rc (expected 0 or 143)" ;; esac
  # Shutdown logs only (expected refusals from earlier tests contain "fatal").
  docker logs --since "$since" "$CONT" >"$WORK/cont09.log" 2>&1
  if grep -i -E 'panic|segfault|fatal' "$WORK/cont09.log" >/dev/null; then
    ko "abnormal shutdown message" "$(grep -i -E 'panic|segfault|fatal' "$WORK/cont09.log")"
  else ok; fi
  CONT_GW=""
}
