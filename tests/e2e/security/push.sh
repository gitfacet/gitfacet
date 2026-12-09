# shellcheck shell=bash
# Bloc PUSH — écriture (remediation-plan.md § 8.4).

# graft_push <identité> <dossier> <oid du blob greffé> : pousse à la main un commit dont
# dev/vol.md pointe sur <oid>, sans fournir le blob. Résultat dans CODE/BODY.
graft_push() {
  local who="$1" name="$2" x="$3" dir t c dt head
  clone "$who" "$name"; dir="$(D "$name")"
  head="$(git -C "$dir" rev-parse HEAD)"
  git -C "$dir" update-index --add --cacheinfo "100644,$x,dev/vol.md"
  t="$(git -C "$dir" write-tree --missing-ok)"
  c="$(git -C "$dir" commit-tree "$t" -p HEAD -m vol)"
  dt="$(git -C "$dir" rev-parse "$t:dev")"
  pack_of "$dir" "$c" "$t" "$dt" >"$WORK/graft-$name.pack"
  raw_push "$who" "$head" "$c" "$WORK/graft-$name.pack"
}
push_refused_raw() { # push_refused_raw <libellé> : refus lisible, amont inchangé
  local label="$1"
  if [ "$CODE" = 200 ] && grep -a -q 'unpack ok' "$BODY" && grep -a -q '^....ok refs/heads/main' "$BODY"; then
    ko "$label : push accepté" "$(head -c 400 "$BODY")"
  else ok; fi
  not_5xx "$label"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$label : tête amont modifiée"; fi
}

sc_T_PUSH_01() {
  local x; x="$(up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r')"
  graft_push bob b "$x"
  push_refused_raw "greffe d'un blob caché"
  cp "$BODY" "$WORK/push01.body"; echo "$CODE" >"$WORK/push01.code"
  check "dev/vol.md absent de l'amont" absent dev/vol.md
  clone bob b2
  sees b2 -- MARQUEUR-SECRET-GRILLE
}
sc_T_PUSH_02() {
  graft_push bob b 1234567890abcdef1234567890abcdef12345678
  push_refused_raw "greffe d'un identifiant inexistant"
  local code1; code1="$(cat "$WORK/push01.code" 2>/dev/null)"
  if [ -z "$code1" ]; then
    local x; x="$(up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r')"
    local c2="$CODE" b2="$BODY"
    graft_push bob b1 "$x"; code1="$CODE"; cp "$BODY" "$WORK/push01.body"
    CODE="$c2"; BODY="$b2"
  fi
  if [ "$CODE" = "$code1" ] && cmp -s "$BODY" "$WORK/push01.body"; then ok
  else ko "T-PUSH-01 et T-PUSH-02 : réponses différentes ($code1 / $CODE)" "$(head -c 300 "$BODY")"; fi
}

# push_index <identité> <dossier> <libellé> : commit de l'index puis push ; refus attendu.
push_index_refused() {
  commit_index "$2" "$3"; push "$1" "$2"
  expect_rcfail "$3"
  case "$OUT" in *" 500 "*|*"HTTP 5"*) ko "$3 : 5xx" "$OUT" ;; *) ok ;; esac
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$3 : tête amont modifiée"; fi
}
sc_T_PUSH_04() {
  local c
  clone bob b; blob_add b dev/lien "../rh/direction/grille-salaires.md" 120000
  push_index_refused bob b "lien symbolique"; expect_out "lien symbolique" " : format"
  clone bob b; c="$(git -C "$(D b)" rev-parse HEAD)"; blob_add b dev/sous-module "" 160000 "$c"
  push_index_refused bob b "sous-module"; expect_out "sous-module" " : format"
  clone bob b; put b dev/.gitmodules $'[submodule "x"]\n\tpath = x\n\turl = ../rh'
  commit b ".gitmodules"; push bob b
  refused_code ".gitmodules" format
}
sc_T_PUSH_05() {
  local p long sha
  long="dev/$(printf 'a%.0s' $(seq 1 5000)).md"
  for p in "dev/../rh/x.md" ".git/config" "dev/.git/hooks/pre-commit" $'dev/x\ny.md' "$long"; do
    clone bob b
    sha="$(printf 'piège\n' | git -C "$(D b)" hash-object -w --stdin)"
    if git -C "$(D b)" update-index --add --cacheinfo "100644,$sha,$p" 2>/dev/null \
      && git -C "$(D b)" write-tree >/dev/null 2>&1; then
      push_index_refused bob b "chemin piège ${p:0:40}"
    else
      ok # refusé par git lui-même
    fi
  done
}
pushes_empty() { # pushes_empty <libellé> <dossier d'état>
  local d="$2/pushes" i n
  for i in 1 2 3 4 5 6 7 8 9 10; do
    n="$(find "$d" -mindepth 1 -maxdepth 1 2>/dev/null | wc -l | tr -d ' ')"
    [ "$n" = 0 ] && break; sleep 0.2
  done
  if [ "$n" = 0 ]; then ok; else ko "$1 : $n entrée(s) dans pushes/" "$(ls -la "$d")"; fi
  local m; m="$(stat -f '%Lp' "$d" 2>/dev/null || stat -c '%a' "$d")"
  if [ "$m" = 700 ]; then ok; else ko "$1 : pushes/ en $m (700 attendu)"; fi
}
sc_T_PUSH_06() {
  local st="$WORK/state-main"
  clone bob b; put b dev/accepte.md "ok"; commit b "accepté"; push bob b; expect_rc0 "push accepté"
  pushes_empty "après un push accepté" "$st"
  clone bob c; put c rh/x.md "non"; commit c "refusé"; push bob c; expect_rcfail "push refusé"
  pushes_empty "après un push refusé" "$st"
  head -c 20971520 /dev/urandom >"$WORK/gros.bin"
  { pkt_nul "$BASE $BASE refs/heads/main" " report-status"; printf '0000PACK'; cat "$WORK/gros.bin"; } >"$WORK/coupe.req"
  raw_get bob "/private/depot.git/info/refs?service=git-receive-pack"
  curl -s -o /dev/null -m 1 --limit-rate 2M -H "Authorization: Basic $(printf 'bob:bob' | base64)" \
    -H "Content-Type: application/x-git-receive-pack-request" --data-binary "@$WORK/coupe.req" \
    "$GW/private/depot.git/git-receive-pack"
  sleep 2
  pushes_empty "après un push coupé" "$st"
}
sc_T_PUSH_07() {
  local st="$WORK/state-p7" port pid
  rm -rf "$st"
  SEC_STATE="$st" sec_gateway p7 || { ko "passerelle p7"; return; }
  port="$(cat "$WORK/port-p7")"
  head -c 20971520 /dev/urandom >"$WORK/gros.bin"
  { pkt_nul "$BASE $BASE refs/heads/main" " report-status"; printf '0000PACK'; cat "$WORK/gros.bin"; } >"$WORK/coupe.req"
  curl -s -o /dev/null -m 5 --limit-rate 1M -H "Authorization: Basic $(printf 'bob:bob' | base64)" \
    -H "Content-Type: application/x-git-receive-pack-request" --data-binary "@$WORK/coupe.req" \
    "http://127.0.0.1:$port/private/depot.git/git-receive-pack" &
  pid=$!
  sleep 2
  mkdir -p "$st/pushes/reste-simule/objects"
  sec_stop p7 KILL
  wait "$pid" 2>/dev/null
  if [ -n "$(ls -A "$st/pushes" 2>/dev/null)" ]; then ok; else ko "aucun reste avant redémarrage (test non significatif)"; fi
  SEC_STATE="$st" sec_gateway p7 || { ko "redémarrage p7"; return; }
  pushes_empty "après redémarrage" "$st"
  sec_stop p7
}
sc_T_PUSH_08() {
  local port i accepted=0 limited=0
  sec_gateway debit GITACL_PUSHES_PER_MINUTE=6 || { ko "passerelle debit"; return; }
  port="$(cat "$WORK/port-debit")"
  local url="http://127.0.0.1:$port/private/depot.git"
  clone bob b "$url"
  for i in $(seq 1 20); do
    put b "dev/debit-$i.md" "$i"; commit b "débit $i"; push bob b
    if [ "$RC" -eq 0 ]; then accepted=$((accepted + 1))
    else
      out_has "trop-de-pushs" && limited=$((limited + 1))
      gi bob b fetch -q origin; fresh b
    fi
  done
  if [ "$accepted" -ge 1 ] && [ "$accepted" -le 6 ]; then ok; else ko "pushs acceptés : $accepted (1 à 6 attendus)"; fi
  if [ "$limited" -ge 14 ]; then ok; else ko "refus « trop de pushs » : $limited (≥ 14 attendus)"; fi
  clone alice a "$url"; put a dev/alice-debit.md "a"; commit a "alice"; push alice a
  expect_rc0 "push d'alice pendant la limite de bob"
  if [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/ready")" = 200 ]; then ok; else ko "/ready pendant la limite"; fi
  sec_stop debit
}
