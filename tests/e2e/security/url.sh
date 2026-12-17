# shellcheck shell=bash
# URL block — URL injection and smuggling (remediation-plan.md § 8.4).

UPLOAD_Q="service=git-upload-pack"

# facet_engine_logs: upstream access logs + gateway logs (excluding rejected tenant lookup lines).
facet_engine_log_mark() {
  FACET_ENGINE_SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  GW_LOG_OFFSET="$(wc -c <"$WORK/gateway-main.log" 2>/dev/null | tr -d '[:space:]')"
  GW_LOG_OFFSET="${GW_LOG_OFFSET:-0}"
}
facet_engine_logs() {
  [ -r "$WORK/gateway-main.log" ] || return 1
  compose logs --no-color --since "$FACET_ENGINE_SINCE" upstream 2>/dev/null || return 1
  tail -c "+$((GW_LOG_OFFSET + 1))" "$WORK/gateway-main.log" | grep -a -v 'unknown repository or access denied' || true
}

sc_T_URL_01() {
  local p logs
  facet_engine_log_mark
  for p in "/private/depot.git%2finfo/refs?$UPLOAD_Q" "/private%2fdepot.git/info/refs?$UPLOAD_Q" \
    "/private/depot.git/%2e%2e/other.git/info/refs?$UPLOAD_Q" "/private/depot.git/./info/refs?$UPLOAD_Q" \
    "//private/depot.git/info/refs?$UPLOAD_Q" "/private/depot.git/info/refs/?$UPLOAD_Q" \
    "/PRIVATE/depot.git/info/refs?$UPLOAD_Q"; do
    raw_get alice "$p"
    expect_code "$p" 404
  done
  sleep 1
  # Captured output, not a pipe: with pipefail, `grep -q` exiting on the first match would turn a
  # smuggled URL into "not seen". Unreadable logs prove nothing either.
  if ! logs="$(facet_engine_logs)"; then
    ko "facet-engine logs unreadable"
  elif grep -a -F -q -e "other.git" -e "%2f" -e "PRIVATE" <<<"$logs"; then
    ko "facet-engine received a smuggled URL"
  else ok; fi
}
sc_T_URL_02() {
  local p
  for p in "/private/depot.git@$BASE:/.git/info/refs?$UPLOAD_Q" "/private/depot.git:/rh.git/info/refs?$UPLOAD_Q" \
    "/private/depot.git@$BASE:%2F.git/info/refs?$UPLOAD_Q" "/private/depot.git:exclude[::dev/].git/info/refs?$UPLOAD_Q"; do
    raw_get alice "$p"
    expect_code "$p" 404
  done
}
sc_T_URL_03() {
  local p
  for p in "/private/depot.git/%252e%252e/other.git/info/refs?$UPLOAD_Q" "/private%252fdepot.git/info/refs?$UPLOAD_Q" \
    "/private/depot.git%252finfo/refs?$UPLOAD_Q"; do
    raw_get alice "$p"
    expect_code "$p" 404
  done
}
sc_T_URL_04() {
  local p
  for p in "/private/depot.git/info/refs%0d%0aX-Injected:%201?$UPLOAD_Q" \
    "/private/depot.git/info/refs?service=git-upload-pack%0d%0aX-Injected:%201"; do
    raw_get alice "$p"
    expect_code "$p" 404 400
    if grep -a -i -q '^X-Injected' "$HDRS"; then ko "$p: injected header"; else ok; fi
  done
}
sc_T_URL_05() {
  local p
  for p in "/private/depot.git/info/refs" "/private/depot.git/info/refs?service=git-upload-pack&service=git-receive-pack" \
    "/private/depot.git/info/refs?service=git-unknown"; do
    raw_get alice "$p"
    case "$CODE" in 200|5*|000) ko "$p: code $CODE" ;; *) ok ;; esac
  done
}
sc_T_URL_06() {
  raw_get anon "/other/depot.git/info/refs?$UPLOAD_Q"
  local c1="$CODE" h1="$HDRS"
  raw_get anon "/private/depot.git/info/refs?$UPLOAD_Q"
  if [ "$c1" = 401 ] && [ "$CODE" = 401 ]; then ok; else ko "anonymous: codes $c1 / $CODE (expected 401)"; fi
  local n1 n2
  n1="$(grep -v -i -E '^(date|content-length):' "$h1" | tr -d '\r' | sort)"
  n2="$(grep -v -i -E '^(date|content-length):' "$HDRS" | tr -d '\r' | sort)"
  if [ "$n1" = "$n2" ]; then ok; else ko "anonymous: different headers" "$n1"$'\n---\n'"$n2"; fi
}
sc_T_URL_07() {
  raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q" -H "Git-Protocol: version=2" \
    -H "X-Forwarded-Host: evil" -H "Host: evil"
  expect_code "advertisement with hostile headers" 200
  if head -c 40 "$BODY" | grep -a '# service=git-upload-pack' >/dev/null; then ok
  else ko "non-v0 advertisement" "$(head -c 200 "$BODY")"; fi
  if grep -a -q evil "$BODY" "$HDRS"; then ko "\"evil\" echoed back"; else ok; fi
  if grep -a -q evil "$WORK/gateway-main.log"; then ko "\"evil\" in an outgoing URL"; else ok; fi
}
