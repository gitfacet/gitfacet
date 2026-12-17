# shellcheck shell=bash
# FUITE block — information leaks (remediation-plan.md § 8.4).
# T-FUITE-05 scans everything recorded by the suite: run-security.sh always runs it last.

# UPLOAD_Q: defined in url.sh.
# shellcheck disable=SC2153
FUITE_INTERNAL='facet-engine|127\.0\.0\.1|upstream|:exclude|::rh'

# headers_ok <label> [vary]: Cache-Control no-store + private, Vary Authorization, no Server header.
headers_ok() {
  local label="$1" cc vary
  cc="$(hdr cache-control)"; vary="$(hdr vary)"
  case "$cc" in *no-store*private*|*private*no-store*) ok ;; *) ko "$label: Cache-Control '$cc'" ;; esac
  if [ "${2:-vary}" = vary ]; then
    case "$vary" in *[Aa]uthorization*) ok ;; *) ko "$label: Vary '$vary'" ;; esac
  fi
  if grep -i -q -E '^(server|x-powered-by):' "$HDRS"; then ko "$label: Server/X-Powered-By header present"; else ok; fi
}
# no_internal <label>: response body contains no internal detail or secret marker.
no_internal() {
  if grep -a -i -q -E "$FUITE_INTERNAL" "$BODY"; then ko "$1: internal detail" "$(head -c 300 "$BODY")"; else ok; fi
  assert_no_marker "$1" "$BODY"
}
# view_tip <identity>: tip advertised to this identity (first line of advertisement).
view_tip() {
  raw_get "$1" "/private/depot.git/info/refs?$UPLOAD_Q"
  grep -a -o -E '[0-9a-f]{40} HEAD' "$BODY" | head -1 | cut -c1-40
}

# bench_ps: command lines of processes spawned by this suite (descendants of this script:
# gateways, git, curl…), excluding unrelated host processes.
bench_ps() {
  ps -A -o pid= -o ppid= -o args= | python3 -c '
import sys
root, procs = int(sys.argv[1]), {}
for line in sys.stdin:
    pid, ppid, args = (line.strip().split(None, 2) + [""])[:3]
    procs[int(pid)] = (int(ppid), args)
def under(p):
    while p in procs and p > 1:
        if p == root:
            return True
        p = procs[p][0]
    return False
for pid, (_, args) in procs.items():
    if pid != root and under(pid):
        print(args)
' "$$"
}

sc_T_FUITE_01() {
  raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "advertisement" 200; headers_ok "200 advertisement"
  raw_get anon "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "anonymous" 401; headers_ok "401"
  raw_want bob "$(openssl rand -hex 20)"; expect_code "unadvertised want" 403; headers_ok "403"
  raw_get alice "/other/depot.git/info/refs?$UPLOAD_Q"; expect_code "unknown repo" 404; headers_ok "404"
  printf '0000' >"$WORK/fuite01.req"
  raw_post julien /private/depot.git/git-receive-pack application/x-git-receive-pack-request "$WORK/fuite01.req"
  expect_code "push refusal (julien)" 403 200; headers_ok "push refusal"
  raw_get anon /ready; expect_code "/ready" 200; headers_ok "/ready"
  raw_get anon /healthz; expect_code "/healthz" 200; headers_ok "/healthz" no-vary
  # Unreachable facet-engine: 502 on advertisement, 503 on /ready.
  SEC_WAIT=healthz sec_gateway fuite01 GITACL_CACHE_DIR="$WORK/state-fuite01" GITACL_UPSTREAM_URL=http://127.0.0.1:9 || { ko "gateway without facet-engine"; return; }
  local gw; gw="http://127.0.0.1:$(cat "$WORK/port-fuite01")"
  GW_BASE="$gw" raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "facet-engine unreachable" 502 503; headers_ok "50x advertisement"
  GW_BASE="$gw" raw_get anon /ready; expect_code "/ready without facet-engine" 503; headers_ok "503 /ready"
  sec_stop fuite01
  jwt_up || { ko "oidc gateway"; return; }
  GW_BASE="$JWT_GW" raw_get anon /.well-known/oauth-protected-resource
  expect_code "discovery" 200; headers_ok "discovery"
}
sc_T_FUITE_02() {
  raw_get zoe "/private/depot.git/info/refs?$UPLOAD_Q"
  not_5xx "zoe advertisement"
  if grep -a -q -E 'direction|confidentiel|managers|juridique' "$BODY"; then ko "zoe: hidden name leaked" "$(head -c 300 "$BODY")"; else ok; fi
  clone bob b; expect_rc0 "clone bob"
  local d n1 n2 c1 c2; d="$(D b)"
  put b rh/direction/new.md "x"; commit b "hidden folder"; c1="$(git -C "$d" rev-parse HEAD | cut -c1-8)"; push bob b
  expect_rcfail "push in hidden folder"
  n1="$(printf '%s\n' "$OUT" | grep -E 'git-acl: (denied:|refusé :)' | sed -e 's#rh/direction#<D>#g' -e "s#commit $c1#commit <C>#g")"
  git -C "$d" reset -q --hard origin/main
  put b zz-nonexistent/new.md "x"; commit b "nonexistent folder"; c2="$(git -C "$d" rev-parse HEAD | cut -c1-8)"; push bob b
  expect_rcfail "push in nonexistent folder"
  n2="$(printf '%s\n' "$OUT" | grep -E 'git-acl: (denied:|refusé :)' | sed -e 's#zz-nonexistent#<D>#g' -e "s#commit $c2#commit <C>#g")"
  if [ -n "$n1" ] && [ "$n1" = "$n2" ]; then ok; else ko "different messages (hidden vs nonexistent)" "$n1"$'\n---\n'"$n2"; fi
  if grep -q -E 'direction|confidentiel|managers|@' <<<"$n1"; then ko "hidden name in refusal" "$n1"; else ok; fi
}
sc_T_FUITE_03() {
  raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
  raw_want bob "$(openssl rand -hex 20)"
  not_5xx "unadvertised want"; no_internal "unadvertised want"
  local tip req="$WORK/fuite03.req"; tip="$(view_tip bob)"
  pkt "want $tip multi_ack side-band-64k"$'\n' >"$req"
  raw_post bob /private/depot.git/git-upload-pack application/x-git-upload-pack-request "$req"
  not_5xx "truncated request"; no_internal "truncated request"
}
sc_T_FUITE_04() {
  up_exec sh -c "printf '#!/bin/sh\necho Write access to repository not granted: $MARK_UPSTREAM >&2\nexit 1\n' > $REPO_PATH/hooks/pre-receive && chmod +x $REPO_PATH/hooks/pre-receive"
  clone bob b
  put b dev/fuite04.md "x"; commit b "upstream refusal"; push bob b
  up_exec rm -f "$REPO_PATH/hooks/pre-receive"
  expect_rcfail "push refused by upstream"
  expect_out "push refused by upstream" ": upstream"
  printf '%s' "$OUT" >"$WORK/fuite04.out"
  assert_no_marker "push output" "$WORK/fuite04.out"
  # Lines from gateway ("remote:"); other lines are the URL the client itself provided.
  local remote_lines; remote_lines="$(grep -a '^remote:' "$WORK/fuite04.out")"
  if grep -a -q -i -E 'facet-engine|127\.0\.0\.1|http://' <<<"$remote_lines"; then
    ko "internal detail in output" "$OUT"; else ok; fi
  assert_no_marker "gateway log" "$WORK/gateway-main.log"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "upstream modified despite refusal"; fi
}
sc_T_FUITE_06() {
  RUST_LOG=info sec_gateway fuite06 || { ko "fuite06 gateway"; return; }
  local u url; url="http://127.0.0.1:$(cat "$WORK/port-fuite06")/private/depot.git"
  for u in alice bob claire julien antoine; do clone "$u" "x-$u" "$url"; done
  if grep -a -E 'rh/direction|confidentiel' "$WORK/gateway-fuite06.log" >/dev/null; then
    ko "hidden folder name in info log" "$(grep -a -E 'rh/direction|confidentiel' "$WORK/gateway-fuite06.log" | head -3)"
  else ok; fi
  sec_stop fuite06
}
sc_T_FUITE_07() {
  cont_up || { ko "container startup"; return; }
  clone bob b "$CONT_URL"
  put b dev/fuite07.md "x"; commit b "observed push"
  ( for _ in 1 2 3; do g alice clone -q "$URL" "$WORK/c/$SC/h-$RANDOM" >/dev/null 2>&1; done ) &
  local bg=$!
  ( cd "$(D b)" && g bob push -q origin HEAD:main >/dev/null 2>&1 ) &
  local bg2=$!
  : >"$WORK/ps-host.txt"; : >"$WORK/ps-container.txt"
  for _ in $(seq 1 15); do
    bench_ps >>"$WORK/ps-host.txt"
    docker top "$CONT" -eo args >>"$WORK/ps-container.txt" 2>/dev/null
    sleep 0.2
  done
  wait "$bg" "$bg2" 2>/dev/null
  assert_no_marker "command lines (host)" "$WORK/ps-host.txt"
  assert_no_marker "command lines (container)" "$WORK/ps-container.txt"
}
sc_T_FUITE_08() {
  cont_image || { ko "image"; return; }
  docker history --no-trunc "$SECURITY_IMAGE" >"$WORK/history.txt" 2>&1
  if grep -a -q -E 'SECRET-|PRIVATE KEY|jeton-de-service' "$WORK/history.txt"; then ko "secret in image history"; else ok; fi
  # All layers (nested tar archives, compressed or not): .env files, real private PEM keys
  # (header followed by base64; OpenSSH binaries contain only the header), markers.
  local hits
  hits="$(docker save "$SECURITY_IMAGE" | python3 -c '
import io, re, sys, tarfile
key = re.compile(rb"-----BEGIN [A-Z ]*PRIVATE KEY-----\r?\n[A-Za-z0-9+/=]{40}")
mark = re.compile(rb"SECRET-[A-Z]+-[0-9a-f]{6}|jeton-de-service-amont")
hits = set()
def scan(fobj, where):
    try:
        t = tarfile.open(fileobj=fobj, mode="r|*")
    except tarfile.TarError:
        return False
    for m in t:
        if not m.isfile():
            continue
        if re.search(r"(^|/)\.env$", m.name):
            hits.add(f"{where}{m.name} (.env)")
        data = t.extractfile(m).read()
        if not scan(io.BytesIO(data), f"{where}{m.name}!"):
            if key.search(data):
                hits.add(f"{where}{m.name} (private key)")
            for x in set(mark.findall(data)):
                hits.add(f"{where}{m.name} ({x.decode()})")
    return True
scan(sys.stdin.buffer, "")
print("; ".join(sorted(hits)))
')"
  if [ -z "$hits" ]; then ok; else ko "image: $hits"; fi
}
sc_T_FUITE_09() {
  cont_up || { ko "container startup"; return; }
  local gateway_count
  gateway_count="$(cx sh -c 'pgrep -f git-acl-gateway | wc -l' | tr -d '[:space:]')"
  if [ "$gateway_count" -ge 1 ]; then ok; else ko "git-acl-gateway process not found"; fi
  if cx sh -c 'pgrep -af "josh-proxy|FacetEngine" >/dev/null 2>&1'; then
    ko "legacy josh-proxy or FacetEngine process found"
  else ok; fi
  local hits
  hits="$(cx sh -c 'for p in /proc/[0-9]*; do c=$(cat "$p/comm" 2>/dev/null || true); case "$c" in git-acl-gateway|tini|sh) continue;; esac; tr "\0" "\n" <"$p/environ" 2>/dev/null; done' | grep -E '^(GITACL_UPSTREAM_TOKEN|GITHUB_TOKEN|OIDC_CLI_CLIENT_SECRET|INTERNAL_API_SECRET)=' || true)"
  if [ -n "$hits" ]; then ko "secret in non-gateway process" "$hits"; else ok; fi
}
sc_T_FUITE_10() {
  jwt_up || { ko "oidc gateway"; return; }
  GW_BASE="$JWT_GW" raw_get anon /.well-known/oauth-protected-resource -H "Host: evil.example"
  expect_code "discovery (hostile Host)" 200
  if grep -a -q '"resource":"https://gateway.example.test' "$BODY"; then ok; else ko "resource != PUBLIC_URL" "$(cat "$BODY")"; fi
  if grep -a -q 'evil' "$BODY" "$HDRS"; then ko "evil.example echoed back"; else ok; fi
}
# Last test in the suite: nothing may contain a secret marker. Single exception (§ 8.2):
# the CLI client secret inside the discovery document body.
sc_T_FUITE_05() {
  if docker inspect "$CONT" >/dev/null 2>&1; then cont_save_logs; fi
  local f m hit=""
  for f in "$WORK"/gateway-*.log "$CONT_LOG" "$RESP_DIR"/*; do
    [ -e "$f" ] || continue
    for m in $MARKERS; do
      grep -a -q -F -- "$m" "$f" 2>/dev/null || continue
      if [ "$m" = "$MARK_CLI" ] && grep -a -q '"authorization_servers"' "$f"; then continue; fi
      hit="$hit $m@${f#"$WORK"/}"
    done
  done
  if [ -z "$hit" ]; then ok; else ko "markers found:$hit"; fi
}
