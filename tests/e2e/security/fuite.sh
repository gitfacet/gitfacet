# shellcheck shell=bash
# Bloc FUITE — fuites d'informations (remediation-plan.md § 8.4).
# T-FUITE-05 relit tout ce que le banc a enregistré : run-security.sh le place en dernier.

# UPLOAD_Q : défini dans url.sh.
# shellcheck disable=SC2153
FUITE_INTERNAL='josh|127\.0\.0\.1|upstream|:exclude|::rh'

# headers_ok <libellé> [vary] : Cache-Control no-store + private, Vary Authorization, pas de version.
headers_ok() {
  local label="$1" cc vary
  cc="$(hdr cache-control)"; vary="$(hdr vary)"
  case "$cc" in *no-store*private*|*private*no-store*) ok ;; *) ko "$label : Cache-Control « $cc »" ;; esac
  if [ "${2:-vary}" = vary ]; then
    case "$vary" in *[Aa]uthorization*) ok ;; *) ko "$label : Vary « $vary »" ;; esac
  fi
  if grep -i -q -E '^(server|x-powered-by):' "$HDRS"; then ko "$label : en-tête Server/X-Powered-By"; else ok; fi
}
# no_internal <libellé> : corps sans détail interne ni marqueur.
no_internal() {
  if grep -a -i -q -E "$FUITE_INTERNAL" "$BODY"; then ko "$1 : détail interne" "$(head -c 300 "$BODY")"; else ok; fi
  assert_no_marker "$1" "$BODY"
}
# view_tip <identité> : pointe annoncée à cette identité (première ligne de l'annonce).
view_tip() {
  raw_get "$1" "/private/depot.git/info/refs?$UPLOAD_Q"
  grep -a -o -E '[0-9a-f]{40} HEAD' "$BODY" | head -1 | cut -c1-40
}

# bench_ps : lignes de commande des processus lancés par le banc (descendants de ce script :
# passerelles, git, curl…), pas celles du reste du poste.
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
  raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "annonce" 200; headers_ok "200 annonce"
  raw_get anon "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "anonyme" 401; headers_ok "401"
  raw_want bob "$(openssl rand -hex 20)"; expect_code "want non annoncé" 403; headers_ok "403"
  raw_get alice "/autre/depot.git/info/refs?$UPLOAD_Q"; expect_code "dépôt inconnu" 404; headers_ok "404"
  printf '0000' >"$WORK/fuite01.req"
  raw_post julien /private/depot.git/git-receive-pack application/x-git-receive-pack-request "$WORK/fuite01.req"
  expect_code "refus de push (julien)" 403 200; headers_ok "refus de push"
  raw_get anon /ready; expect_code "/ready" 200; headers_ok "/ready"
  raw_get anon /healthz; expect_code "/healthz" 200; headers_ok "/healthz" sans-vary
  # josh injoignable : 502 sur l'annonce, 503 sur /ready.
  SEC_WAIT=healthz sec_gateway fuite01 GITACL_JOSH_URL=http://127.0.0.1:9 || { ko "passerelle sans josh"; return; }
  local gw; gw="http://127.0.0.1:$(cat "$WORK/port-fuite01")"
  GW_BASE="$gw" raw_get alice "/private/depot.git/info/refs?$UPLOAD_Q"; expect_code "josh injoignable" 502 503; headers_ok "50x annonce"
  GW_BASE="$gw" raw_get anon /ready; expect_code "/ready sans josh" 503; headers_ok "503 /ready"
  sec_stop fuite01
  jwt_up || { ko "passerelle oidc"; return; }
  GW_BASE="$JWT_GW" raw_get anon /.well-known/oauth-protected-resource
  expect_code "découverte" 200; headers_ok "découverte"
}
sc_T_FUITE_02() {
  raw_get zoe "/private/depot.git/info/refs?$UPLOAD_Q"
  not_5xx "annonce de zoe"
  if grep -a -q -E 'direction|confidentiel|managers|juridique' "$BODY"; then ko "zoe : nom caché" "$(head -c 300 "$BODY")"; else ok; fi
  clone bob b; expect_rc0 "clone bob"
  local d n1 n2; d="$(D b)"
  put b rh/direction/nouveau.md "x"; commit b "dossier caché"; push bob b
  expect_rcfail "push dans un dossier caché"
  n1="$(printf '%s\n' "$OUT" | grep 'git-acl: refusé' | sed 's#rh/direction#<D>#g')"
  git -C "$d" reset -q --hard origin/main
  put b zz-inexistant/nouveau.md "x"; commit b "dossier inexistant"; push bob b
  expect_rcfail "push dans un dossier inexistant"
  n2="$(printf '%s\n' "$OUT" | grep 'git-acl: refusé' | sed 's#zz-inexistant#<D>#g')"
  if [ -n "$n1" ] && [ "$n1" = "$n2" ]; then ok; else ko "messages différents (caché / inexistant)" "$n1"$'\n---\n'"$n2"; fi
  if printf '%s' "$n1" | grep -q -E 'direction|confidentiel|managers|@'; then ko "nom caché dans le refus" "$n1"; else ok; fi
}
sc_T_FUITE_03() {
  raw_get bob "/private/depot.git/info/refs?$UPLOAD_Q"
  raw_want bob "$(openssl rand -hex 20)"
  not_5xx "want jamais annoncé"; no_internal "want jamais annoncé"
  local tip req="$WORK/fuite03.req"; tip="$(view_tip bob)"
  pkt "want $tip multi_ack side-band-64k"$'\n' >"$req"
  raw_post bob /private/depot.git/git-upload-pack application/x-git-upload-pack-request "$req"
  not_5xx "demande tronquée"; no_internal "demande tronquée"
}
sc_T_FUITE_04() {
  up_exec sh -c "printf '#!/bin/sh\necho Write access to repository not granted: $MARK_UPSTREAM >&2\nexit 1\n' > $REPO_PATH/hooks/pre-receive && chmod +x $REPO_PATH/hooks/pre-receive"
  clone bob b
  put b dev/fuite04.md "x"; commit b "refus amont"; push bob b
  up_exec rm -f "$REPO_PATH/hooks/pre-receive"
  expect_rcfail "push refusé par l'amont"
  expect_out "push refusé par l'amont" " : amont"
  printf '%s' "$OUT" >"$WORK/fuite04.out"
  assert_no_marker "sortie du push" "$WORK/fuite04.out"
  # Lignes venues de la passerelle (« remote: ») ; les autres sont l'adresse que le client a lui-même donnée.
  if grep -a '^remote:' "$WORK/fuite04.out" | grep -a -q -i -E 'josh|127\.0\.0\.1|upstream|http://'; then
    ko "détail interne dans la sortie" "$OUT"; else ok; fi
  assert_no_marker "journal de la passerelle" "$WORK/gateway-main.log"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "amont modifié malgré le refus"; fi
}
sc_T_FUITE_06() {
  RUST_LOG=info sec_gateway fuite06 || { ko "passerelle fuite06"; return; }
  local u url; url="http://127.0.0.1:$(cat "$WORK/port-fuite06")/private/depot.git"
  for u in alice bob claire julien antoine; do clone "$u" "x-$u" "$url"; done
  if grep -a -E 'rh/direction|confidentiel' "$WORK/gateway-fuite06.log" >/dev/null; then
    ko "nom de dossier caché dans le journal info" "$(grep -a -E 'rh/direction|confidentiel' "$WORK/gateway-fuite06.log" | head -3)"
  else ok; fi
  sec_stop fuite06
}
sc_T_FUITE_07() {
  cont_up || { ko "démarrage du conteneur"; return; }
  clone bob b "$CONT_URL"
  put b dev/fuite07.md "x"; commit b "push observé"
  ( for _ in 1 2 3; do g alice clone -q "$URL" "$WORK/c/$SC/h-$RANDOM" >/dev/null 2>&1; done ) &
  local bg=$!
  ( cd "$(D b)" && g bob push -q origin HEAD:main >/dev/null 2>&1 ) &
  local bg2=$!
  : >"$WORK/ps-hote.txt"; : >"$WORK/ps-conteneur.txt"
  for _ in $(seq 1 15); do
    bench_ps >>"$WORK/ps-hote.txt"
    docker top "$CONT" -eo args >>"$WORK/ps-conteneur.txt" 2>/dev/null
    sleep 0.2
  done
  wait "$bg" "$bg2" 2>/dev/null
  assert_no_marker "lignes de commande (hôte)" "$WORK/ps-hote.txt"
  assert_no_marker "lignes de commande (conteneur)" "$WORK/ps-conteneur.txt"
}
sc_T_FUITE_08() {
  cont_image || { ko "image"; return; }
  docker history --no-trunc "$SECURITY_IMAGE" >"$WORK/history.txt" 2>&1
  if grep -a -q -E 'SECRET-|PRIVATE KEY|jeton-de-service' "$WORK/history.txt"; then ko "secret dans l'historique de l'image"; else ok; fi
  # Toutes les couches (archives tar imbriquées, compressées ou non) : fichier .env, vraie clé privée
  # PEM (en-tête suivi de base64 ; les binaires OpenSSH ne contiennent que l'en-tête), marqueurs.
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
                hits.add(f"{where}{m.name} (clé privée)")
            for x in set(mark.findall(data)):
                hits.add(f"{where}{m.name} ({x.decode()})")
    return True
scan(sys.stdin.buffer, "")
print("; ".join(sorted(hits)))
')"
  if [ -z "$hits" ]; then ok; else ko "image : $hits"; fi
}
sc_T_FUITE_09() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local env
  # shellcheck disable=SC2016 # développé dans le conteneur
  env="$(cx sh -c 'for p in /proc/[0-9]*; do [ "$(cat $p/comm 2>/dev/null)" = josh-proxy ] && { tr "\0" "\n" <$p/environ; exit 0; }; done; echo INTROUVABLE')"
  case "$env" in INTROUVABLE*|"") ko "processus josh-proxy introuvable" ;; *) ok ;; esac
  if printf '%s\n' "$env" | grep -q -E '^(GITACL_UPSTREAM_TOKEN|GITHUB_TOKEN|OIDC_CLI_CLIENT_SECRET|INTERNAL_API_SECRET)='; then
    ko "secret dans l'environnement de josh-proxy" "$(printf '%s\n' "$env" | cut -d= -f1 | tr '\n' ' ')"
  else ok; fi
}
sc_T_FUITE_10() {
  jwt_up || { ko "passerelle oidc"; return; }
  GW_BASE="$JWT_GW" raw_get anon /.well-known/oauth-protected-resource -H "Host: evil.example"
  expect_code "découverte (Host hostile)" 200
  if grep -a -q '"resource":"https://passerelle.exemple.test' "$BODY"; then ok; else ko "resource ≠ PUBLIC_URL" "$(cat "$BODY")"; fi
  if grep -a -q 'evil' "$BODY" "$HDRS"; then ko "evil.example renvoyé"; else ok; fi
}
# Dernier test du banc : rien ne doit contenir de marqueur. Exception unique (§ 8.2) : le secret
# du client CLI dans le corps du document de découverte.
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
  if [ -z "$hit" ]; then ok; else ko "marqueurs trouvés :$hit"; fi
}
