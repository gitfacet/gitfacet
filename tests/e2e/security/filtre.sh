# shellcheck shell=bash
# Bloc FILTRE — injection dans le filtre josh par les règles (remediation-plan.md § 8.4).

IDENTITIES="alice bob carole claire julien antoine etienne prestataire"

# refused_code <libellé> <code> : refus côté client avec ce code, amont inchangé.
refused_code() {
  expect_rcfail "$1"
  expect_out "$1" " : $2"
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$1 : tête amont modifiée"; fi
}
# all_announce_200 : T-FILTRE-04, toutes les identités obtiennent leur annonce.
all_announce_200() {
  local u c
  for u in $IDENTITIES; do
    c="$(http_code "$u" "/private/depot.git/info/refs?$UPLOAD_Q")"
    if [ "$c" = 200 ]; then ok; else ko "annonce de $u : $c (200 attendu)"; fi
  done
}

sc_T_FILTRE_01() {
  local p
  for p in 'bob]:/' 'x,::rh/'; do
    clone alice a; put a dev/.permissions "version: 2
grants:
  \"@dev\": write
  alice: admin
  \"$p\": read"
    commit a "principal $p"; push alice a
    refused_code "principal « $p »" format
  done
  all_announce_200
}
sc_T_FILTRE_02() {
  local d
  for d in 'dev/a]:[::rh' 'dev/à voir'; do
    clone alice a; put a "$d/.permissions" $'version: 2\ngrants:\n  bob: read'
    commit a "dossier $d"; push alice a
    refused_code "dossier « $d »" format
  done
  clone bob b; expect_rc0 "clone bob après les refus"
  all_announce_200
}
sc_T_FILTRE_03() {
  clone alice a
  put a "dev/nom avec espace.md" "espace"; commit a "fichier à espace"
  put a dev/ferme/.permissions $'version: 2\ninherit: false\ngrants:\n  alice: admin'
  commit a "dossier fermé"; push alice a
  if [ "$RC" -ne 0 ]; then ko "premier push refusé" "$OUT"; return; fi
  BASE="$(up_head)"
  git -C "$(D a)" mv "dev/nom avec espace.md" "dev/ferme/nom avec espace.md"
  commit_index a "déplacement dans le dossier fermé"; push alice a
  if [ "$RC" -ne 0 ]; then
    expect_out "déplacement refusé" " : format"
  else
    local u
    for u in bob claire julien; do clone "$u" "x-$u"; expect_rc0 "clone $u après le déplacement"; done
  fi
  all_announce_200
}
sc_T_FILTRE_04() { all_announce_200; }
