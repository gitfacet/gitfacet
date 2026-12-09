# shellcheck shell=bash
# Bloc PUSH — écriture (remediation-plan.md § 8.4).

RECEIVE_REFS="/private/depot.git/info/refs?service=git-receive-pack"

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
