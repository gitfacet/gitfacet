# shellcheck shell=bash
# Bloc URL — injection et contrebande dans l'adresse (remediation-plan.md § 8.4).

UPLOAD_Q="service=git-upload-pack"

# josh_seen <motif> : la requête apparaît-elle dans le journal de josh depuis le repère ?
josh_log_mark() { JOSH_SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"; }
josh_seen() { compose logs --no-color --since "$JOSH_SINCE" josh 2>/dev/null | grep -a -F -q -- "$1"; }

sc_T_URL_01() {
  local p
  josh_log_mark
  for p in "/private/depot.git%2finfo/refs?$UPLOAD_Q" "/private%2fdepot.git/info/refs?$UPLOAD_Q" \
    "/private/depot.git/%2e%2e/autre.git/info/refs?$UPLOAD_Q" "/private/depot.git/./info/refs?$UPLOAD_Q" \
    "//private/depot.git/info/refs?$UPLOAD_Q" "/private/depot.git/info/refs/?$UPLOAD_Q" \
    "/PRIVATE/depot.git/info/refs?$UPLOAD_Q"; do
    raw_get alice "$p"
    expect_code "$p" 404
  done
  sleep 1
  if josh_seen "autre.git" || josh_seen "%2f" || josh_seen "PRIVATE"; then
    ko "josh a reçu une adresse contrebandée"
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
  for p in "/private/depot.git/%252e%252e/autre.git/info/refs?$UPLOAD_Q" "/private%252fdepot.git/info/refs?$UPLOAD_Q" \
    "/private/depot.git%252finfo/refs?$UPLOAD_Q"; do
    raw_get alice "$p"
    expect_code "$p" 404
  done
}
sc_T_URL_04() {
  local p
  for p in "/private/depot.git/info/refs%0d%0aX-Injecte:%201?$UPLOAD_Q" \
    "/private/depot.git/info/refs?service=git-upload-pack%0d%0aX-Injecte:%201"; do
    raw_get alice "$p"
    expect_code "$p" 404 400
    if grep -a -i -q '^X-Injecte' "$HDRS"; then ko "$p : en-tête injecté"; else ok; fi
  done
}
sc_T_URL_05() {
  local p
  for p in "/private/depot.git/info/refs" "/private/depot.git/info/refs?service=git-upload-pack&service=git-receive-pack" \
    "/private/depot.git/info/refs?service=git-inconnu"; do
    raw_get alice "$p"
    case "$CODE" in 200|5*|000) ko "$p : code $CODE" ;; *) ok ;; esac
  done
}
sc_T_URL_06() {
  raw_get anon "/autre/depot.git/info/refs?$UPLOAD_Q"
  local c1="$CODE" h1="$HDRS"
  raw_get anon "/private/depot.git/info/refs?$UPLOAD_Q"
  if [ "$c1" = 401 ] && [ "$CODE" = 401 ]; then ok; else ko "anonyme : codes $c1 / $CODE (401 attendu)"; fi
  local n1 n2
  n1="$(grep -v -i -E '^(date|content-length):' "$h1" | tr -d '\r' | sort)"
  n2="$(grep -v -i -E '^(date|content-length):' "$HDRS" | tr -d '\r' | sort)"
  if [ "$n1" = "$n2" ]; then ok; else ko "anonyme : en-têtes différents" "$n1"$'\n---\n'"$n2"; fi
}
sc_T_URL_07() {
  raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q" -H "Git-Protocol: version=2" \
    -H "X-Forwarded-Host: evil" -H "Host: evil"
  expect_code "annonce avec en-têtes hostiles" 200
  if head -c 40 "$BODY" | grep -a -q '# service=git-upload-pack'; then ok
  else ko "annonce non v0" "$(head -c 200 "$BODY")"; fi
  if grep -a -q evil "$BODY" "$HDRS"; then ko "« evil » renvoyé"; else ok; fi
  if grep -a -q evil "$WORK/gateway-main.log"; then ko "« evil » dans une adresse appelée"; else ok; fi
}
