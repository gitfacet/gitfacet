# shellcheck shell=bash
# Scénarios de tests/e2e/SCENARIOS.md, un par fonction sc_<ID>. Chaque scénario part du jeu de
# référence (reset_depot, fait par run-core.sh) ; BASE = tête amont attendue tant que rien n'est
# accepté. Les noms cachés (SECRETS) ne doivent jamais apparaître chez un utilisateur sans droit.

UPLOAD_REFS="/private/depot.git/info/refs?service=git-upload-pack"
NOT_ALLOWED="non-autorise : écriture non autorisée sur ce chemin"

# ---------------------------------------------------------------------------
# Bloc 0 — Authentification et lecture.
# ---------------------------------------------------------------------------
sc_L01() {
  g anon ls-remote "$URL"; expect_rcfail "ls-remote anonyme"
  local h; h="$(curl -s -D - -o /dev/null "$GW$UPLOAD_REFS")"
  case "$h" in *" 401"*) ok ;; *) ko "HTTP 401 attendu" "$h" ;; esac
  case "$h" in *[Ww][Ww][Ww]-[Aa]uthenticate:\ Basic*) ok ;; *) ko "WWW-Authenticate: Basic absent" "$h" ;; esac
  check "aucun dépôt créé" test ! -d "$(D anon)/.git"
}
sc_L02() {
  local id code
  for id in "" Alice "élodie" "../bad"; do
    code="$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Basic $(printf '%s:x' "$id" | base64 | tr -d '\r\n')" "$GW$UPLOAD_REFS")"
    if [ "$code" = 401 ]; then ok; else ko "identifiant « $id » : 401 attendu, $code"; fi
  done
  g Alice ls-remote "$URL"; expect_rcfail "ls-remote Alice"
}
sc_L03() {
  reset_depot sans-all
  local code; code="$(http_code fantome "$UPLOAD_REFS")"
  if [ "$code" = 403 ]; then ok; else ko "fantome : 403 attendu, $code"; fi
  clone fantome f; expect_rcfail "clone fantome"
  expect_out "clone fantome" "403"
  check "aucun .org servi" test ! -e "$(D f)/.org"
}
sc_L04() {
  clone antoine a; expect_rc0 "clone antoine"
  sees a README.md .org/users.yaml rh/direction/grille-salaires.md rh/archives/confidentiel/audit.md \
    users/alice/notes.md users/bob/notes.md juridique/statuts.md rh/direction/annonce-publique/communique.md
  check "HEAD = tête amont" test "$(git -C "$(D a)" rev-parse HEAD)" = "$BASE"
}
sc_L05() {
  clone alice a; expect_rc0 "clone alice"
  sees a README.md .org/users.yaml company-brain/SKILL.md dev/notes.md dev/choix-tech.md \
    dev/sous-dossier/guide.md dev/archives/2025.md rh/politique-rh.md rh/archives/2025.md \
    rh/direction/annonce-publique/communique.md users/alice/notes.md juridique/statuts.md \
    -- grille-salaires MARQUEUR-SECRET-GRILLE rh/direction/.permissions confidentiel MARQUEUR-SECRET-AUDIT \
    users/bob MARQUEUR-BOB
}
sc_L06() {
  clone claire c; expect_rc0 "clone claire"
  sees c rh/.permissions rh/politique-rh.md rh/note-interne.md rh/archives/2025.md README.md \
    -- rh/direction confidentiel grille-salaires MARQUEUR-SECRET-GRILLE MARQUEUR-SECRET-AUDIT \
    communique MARQUEUR-COMMUNIQUE users/ juridique
}
sc_L07() {
  clone carole c; expect_rc0 "clone carole"
  sees c rh/direction/grille-salaires.md rh/archives/confidentiel/audit.md \
    rh/direction/annonce-publique/communique.md rh/politique-rh.md \
    -- users/alice users/bob MARQUEUR-ALICE MARQUEUR-BOB juridique MARQUEUR-STATUTS
}
sc_L08() {
  reset_depot sans-all
  clone prestataire p; expect_rc0 "clone prestataire"
  sees p company-brain/SKILL.md dev/notes.md dev/archives/2025.md dev/sous-dossier/guide.md \
    -- README.md MARQUEUR-README .org/ rh/ users/ juridique MARQUEUR-POLITIQUE
}
sc_L09() {
  clone zoe z; expect_rc0 "clone zoe"
  sees z README.md .org/users.yaml company-brain/SKILL.md dev/notes.md rh/politique-rh.md rh/archives/2025.md \
    -- rh/direction confidentiel MARQUEUR-SECRET-GRILLE MARQUEUR-SECRET-AUDIT users/ juridique MARQUEUR-COMMUNIQUE
}
sc_L10() {
  clone claire c; clone carole ca; clone bob b
  sees c rh/.permissions -- rh/direction/.permissions rh/archives/confidentiel/.permissions
  sees ca rh/.permissions rh/direction/.permissions rh/archives/confidentiel/.permissions \
    rh/direction/annonce-publique/.permissions -- users/alice/.permissions users/bob/.permissions
  sees b users/bob/.permissions dev/.permissions dev/archives/.permissions -- users/alice/.permissions rh/direction
}
sc_L11() {
  clone bob b
  local blob; blob="$(up_git rev-parse main:rh/direction/grille-salaires.md | tr -d '\r')"
  gi bob b fetch origin "$blob"; expect_rcfail "fetch du blob caché"
  gi bob b fetch origin "$BASE"; expect_rcfail "fetch du commit amont"
  check "blob caché absent" sh -c "! git -C '$(D b)' cat-file -e '$blob' 2>/dev/null"
  check "commit amont absent" sh -c "! git -C '$(D b)' cat-file -e '$BASE' 2>/dev/null"
  sees b dev/notes.md -- MARQUEUR-SECRET-GRILLE
}
sc_L12() {
  up_git branch brouillon main; up_git tag v1 main
  local u lines
  for u in antoine bob; do
    g "$u" ls-remote "$URL"; expect_rc0 "ls-remote $u"
    lines="$(printf '%s\n' "$OUT" | awk '{print $2}' | sort | tr '\n' ' ')"
    if [ "$lines" = "HEAD refs/heads/main " ]; then ok; else ko "$u : références annoncées" "$OUT"; fi
  done
  clone bob b
  gi bob b fetch origin brouillon; expect_rcfail "fetch de brouillon"
}
sc_L13() {
  local p code
  for p in "/private/depot.git:/.git/info/refs?service=git-upload-pack" \
    "/private/depot.git@$BASE.git/info/refs?service=git-upload-pack" \
    "/private/autre.git/info/refs?service=git-upload-pack" \
    "/private/depot.git/info/lfs/objects"; do
    code="$(http_code alice "$p")"
    if [ "$code" = 404 ]; then ok; else ko "$p : 404 attendu, $code"; fi
  done
}
sc_L14() {
  up_change "rh: droits invalides" "printf 'version: 2\ngrants:\n  \"@rh\": write\ndeny:\n  bob: read\n' > rh/.permissions"
  local u code
  for u in antoine bob; do
    code="$(http_code "$u" "$UPLOAD_REFS")"
    if [ "$code" = 503 ]; then ok; else ko "$u pendant l'invalidité : 503 attendu, $code"; fi
  done
  code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 503 ]; then ok; else ko "/ready pendant l'invalidité : 503 attendu, $code"; fi
  up_change "rh: droits corrigés" "printf 'version: 2\ngrants:\n  \"@all\": read\n  \"@rh\": write\n  \"@rh-directors\": admin\n' > rh/.permissions"
  code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 200 ]; then ok; else ko "/ready après correction : 200 attendu, $code"; fi
  clone bob b; expect_rc0 "clone bob après correction"
  clone antoine a; expect_rc0 "clone antoine après correction"
}

# ---------------------------------------------------------------------------
# Bloc 1 — Ajouter un fichier.
# ---------------------------------------------------------------------------
add_push() { # add_push <identité> <dossier> <chemin> : clone, ajoute, pousse
  clone "$1" "$2"; put "$2" "$3" "contenu $3"; commit "$2" "ajout $3"; push "$1" "$2"
}
sc_A01() { add_push bob b dev/nouveau.md; accepted A01 bob b 1 dev/nouveau.md; check "fichier amont" up_has dev/nouveau.md; }
sc_A02() { add_push bob b dev/sous-dossier/tuto.md; accepted A02 bob b 1 dev/sous-dossier/tuto.md; check "fichier amont" up_has dev/sous-dossier/tuto.md; }
sc_A03() { add_push bob b dev/sprint-1/plan.md; accepted A03 bob b 1 dev/sprint-1/plan.md; check "fichier amont" up_has dev/sprint-1/plan.md; }
sc_A04() { add_push bob b dev/archives/2026.md; accepted A04 bob b 1 dev/archives/2026.md; check "fichier amont" up_has dev/archives/2026.md; }
sc_A05() {
  reset_depot sans-all
  local readme; readme="$(up_git rev-parse main:README.md | tr -d '\r')"
  add_push prestataire p company-brain/guide.md
  accepted A05 prestataire p 1 company-brain/guide.md
  check "fichier amont" up_has company-brain/guide.md
  check "README.md inchangé" test "$(up_git rev-parse main:README.md | tr -d '\r')" = "$readme"
}
sc_A06() {
  add_push alice a dev/adr.md; accepted "A06 alice" alice a 1 dev/adr.md
  add_push carole c rh/direction/budget.md; accepted "A06 carole" carole c 1 rh/direction/budget.md
  check "dev/adr.md amont" up_has dev/adr.md
  check "rh/direction/budget.md amont" up_has rh/direction/budget.md
}
sc_A07() {
  clone bob b
  add_push alice a users/alice/todo.md; accepted A07 alice a 1 users/alice/todo.md
  gi bob b fetch -q origin; expect_rc0 "fetch bob"
  check "bob ne reçoit pas todo.md" sh -c "! git -C '$(D b)' log --all --stat | grep -q todo.md"
  check "fichier amont" up_has users/alice/todo.md
}
sc_A08() { add_push antoine a juridique/annexe.md; accepted A08 antoine a 1 juridique/annexe.md; check "fichier amont" up_has juridique/annexe.md; }
sc_A09() {
  local u
  for u in alice zoe; do
    add_push "$u" "$u" note-racine.md; refused "A09 $u" "note-racine.md : $NOT_ALLOWED"
  done
}
sc_A10() {
  add_push bob b rh/intrus.md; refused "A10 bob" "rh/intrus.md : non-autorise"
  add_push julien j dev/intrus.md; refused "A10 julien" "dev/intrus.md : non-autorise"
  add_push zoe z company-brain/intrus.md; refused "A10 zoe" "company-brain/intrus.md : non-autorise"
}
sc_A11() { add_push bob b rh/nimportequoi/x.md; refused A11 "rh/nimportequoi/x.md : $NOT_ALLOWED"; }
sc_A12() {
  add_push bob b rh/direction/x.md; refused "A12 bob" "rh/direction/x.md : $NOT_ALLOWED" grille-salaires
  check "une seule ligne" test "$(refusal_lines)" = 1
  add_push alice a users/bob/x.md; refused "A12 alice" "users/bob/x.md : $NOT_ALLOWED" notes.md
  check "une seule ligne" test "$(refusal_lines)" = 1
}
sc_A13() { add_push claire c rh/direction/x.md; refused A13 "rh/direction/x.md : $NOT_ALLOWED" grille-salaires; }
sc_A14() {
  local perms=$'version: 2\ninherit: false\ngrants:\n  alice: admin'
  clone bob b; put b dev/secret/.permissions "$perms"; commit b "secret"; push bob b
  refused "A14 bob" "dev/secret/.permissions : non-autorise"
  clone alice a; put a dev/secret/.permissions "$perms"; put a dev/secret/plan.md "plan MARQUEUR-PLAN-SECRET"
  commit a "secret"; push alice a
  accepted "A14 alice" alice a 1 dev/secret/.permissions dev/secret/plan.md
  clone bob b2; sees b2 dev/notes.md -- dev/secret MARQUEUR-PLAN-SECRET
}
sc_A15() {
  local ops=$'version: 1\nmembers:\n  - julien'
  clone carole c; put c .org/groups/ops.yaml "$ops"; commit c ops; push carole c
  refused "A15 (a) carole" ".org/groups/ops.yaml : non-autorise"
  clone antoine a; put a .org/groups/all.yaml "$ops"; commit a all; push antoine a
  refused "A15 (c) all.yaml" ".org/groups/all.yaml : format"
  fresh a; put a .org/groups/ops.yaml "$ops"; commit a ops; push antoine a
  accepted "A15 (b) antoine" antoine a 1 .org/groups/ops.yaml
  check "ops.yaml amont" up_has .org/groups/ops.yaml
  check "all.yaml absent" absent .org/groups/all.yaml
}
sc_A16() {
  clone claire cl
  clone carole c; put c rh/direction/secret-2026.md "MARQUEUR-SECRET-2026"; commit c "MSG-SECRET-2026"; push carole c
  accepted A16 carole c 1 rh/direction/secret-2026.md
  gi claire cl fetch -q origin; expect_rc0 "fetch claire"
  clone claire cl2
  local d
  for d in cl cl2; do sees "$d" rh/politique-rh.md -- secret-2026 MARQUEUR-SECRET-2026 MSG-SECRET-2026; done
}

# ---------------------------------------------------------------------------
# Bloc 2 — Supprimer.
# ---------------------------------------------------------------------------
rm_push() { # rm_push <identité> <dossier> <chemin…>
  local u="$1" d="$2"; shift 2
  clone "$u" "$d"; git -C "$(D "$d")" rm -q -r -- "$@"; commit "$d" "suppression $*"; push "$u" "$d"
}
sc_S01() { rm_push bob b dev/notes.md; accepted S01 bob b 1 dev/notes.md; check "supprimé" absent dev/notes.md; check "autre intact" up_has dev/choix-tech.md; }
sc_S02() { rm_push bob b dev/sous-dossier/guide.md; accepted S02 bob b 1 dev/sous-dossier/guide.md; check "supprimé" absent dev/sous-dossier/guide.md; }
sc_S03() { rm_push alice a users/alice/notes.md; accepted S03 alice a 1 users/alice/notes.md; check "supprimé" absent users/alice/notes.md; }
sc_S04() { rm_push carole c rh/direction/grille-salaires.md; accepted S04 carole c 1 rh/direction/grille-salaires.md; check "supprimé" absent rh/direction/grille-salaires.md; }
sc_S05() {
  rm_push julien j rh/politique-rh.md; refused "S05 julien" "rh/politique-rh.md : non-autorise"
  rm_push bob b rh/politique-rh.md; refused "S05 bob" "rh/politique-rh.md : non-autorise"
  rm_push zoe z README.md; refused "S05 zoe" "README.md : non-autorise"
}
sc_S06() { rm_push alice a rh/direction/annonce-publique/communique.md; refused S06 "rh/direction/annonce-publique/communique.md : non-autorise" grille-salaires; }
sc_S07() {
  rm_push claire c rh/archives
  accepted S07 claire c 1 rh/archives/2025.md
  check "rh/archives/2025.md supprimé" absent rh/archives/2025.md
  check "audit.md intact" up_has rh/archives/confidentiel/audit.md
  check "confidentiel/.permissions intact" up_has rh/archives/confidentiel/.permissions
}
sc_S08() {
  rm_push bob b dev/.permissions; refused "S08 bob" "dev/.permissions : non-autorise"
  rm_push carole c rh/direction/.permissions
  accepted "S08 carole" carole c 1 rh/direction/.permissions
  check ".permissions supprimé" absent rh/direction/.permissions
  clone claire cl
  sees cl rh/direction/grille-salaires.md
  local n; n="$(git -C "$(D cl)" log --format=%s -- rh/direction | tr '\n' '|')"
  if [ "$n" = "suppression rh/direction/.permissions|" ]; then ok; else ko "claire voit rh/direction avant le commit" "$n"; fi
}
sc_S09() { rm_push antoine a .org/users.yaml; refused S09 ".org/users.yaml : format : .org/users.yaml is required"; }
sc_S10() { rm_push antoine a .org/groups/dev.yaml; refused S10 ".org/groups/dev.yaml : format"; }
sc_S11() {
  up_change "org: groupe inutile" "printf 'version: 1\nmembers:\n  - julien\n' > .org/groups/inutile.yaml"
  BASE="$(up_head)"; snap_trees
  rm_push carole c .org/groups/inutile.yaml; refused "S11 carole" ".org/groups/inutile.yaml : non-autorise"
  rm_push antoine a .org/groups/inutile.yaml
  accepted "S11 antoine" antoine a 1 .org/groups/inutile.yaml
  check "supprimé" absent .org/groups/inutile.yaml
}

# ---------------------------------------------------------------------------
# Bloc 3 — Modifier.
# ---------------------------------------------------------------------------
edit_push() { # edit_push <identité> <dossier> <chemin> [message]
  clone "$1" "$2"; put "$2" "$3" "modifié par $1"; commit "$2" "${4:-modif $3}"; push "$1" "$2"
}
sc_M01() {
  clone bob b; put b dev/notes.md "nouvelles notes MARQUEUR-M01"
  GIT_AUTHOR_DATE='2026-03-04T05:06:07Z' git -C "$(D b)" commit -qam "M01 : notes" >/dev/null
  push bob b; accepted M01 bob b 1 dev/notes.md
  check "contenu exact" up_contains dev/notes.md MARQUEUR-M01
  local meta; meta="$(up_git log -1 --format='%s|%an|%ae|%aI' main | tr -d '\r')"
  case "$meta" in # %aI : « +00:00 » ou « Z » selon la version de git
    "M01 : notes|bob|bob@example.test|2026-03-04T05:06:07+00:00" | \
      "M01 : notes|bob|bob@example.test|2026-03-04T05:06:07Z") ok ;;
    *) ko "message/auteur/date" "$meta" ;;
  esac
}
sc_M02() {
  clone bob b
  put b dev/choix-tech.md "v2"; commit b "M02 c1"
  put b dev/notes.md "v2"; commit b "M02 c2"
  push bob b; accepted M02 bob b 2 dev/choix-tech.md dev/notes.md
  local s; s="$(up_git log -2 --format=%s main | tr -d '\r' | tr '\n' '|')"
  if [ "$s" = "M02 c2|M02 c1|" ]; then ok; else ko "messages conservés" "$s"; fi
}
sc_M03() {
  edit_push julien j rh/politique-rh.md; refused "M03 julien" "rh/politique-rh.md : non-autorise"
  edit_push bob b README.md; refused "M03 bob" "README.md : non-autorise"
  edit_push alice a juridique/statuts.md; refused "M03 alice" "juridique/statuts.md : non-autorise"
}
sc_M04() {
  clone bob b; put b dev/choix-tech.md "v2"; put b dev/notes.md "v2"; commit b "M04"; push bob b
  accepted M04 bob b 1 dev/choix-tech.md dev/notes.md
}
sc_M05() {
  clone antoine a; put a dev/notes.md "v2"; put a rh/politique-rh.md "v2"; commit a "M05"; push antoine a
  accepted M05 antoine a 1 dev/notes.md rh/politique-rh.md
}
sc_M06() {
  clone carole c; put c rh/politique-rh.md "v2"; put c rh/direction/grille-salaires.md "v2"; commit c "M06 mixte"; push carole c
  refused "M06 mixte" "rh/direction/grille-salaires.md : lecteurs-differents : séparez ce commit par dossier"
  fresh c
  put c rh/politique-rh.md "v2"; commit c "M06 politique"
  put c rh/direction/grille-salaires.md "v2"; commit c "M06 grille"
  push carole c; accepted "M06 séparés" carole c 2 rh/politique-rh.md rh/direction/grille-salaires.md
}
sc_M07() {
  clone bob b; put b dev/notes.md "v2"; put b rh/politique-rh.md "v2"; commit b "M07"; push bob b
  refused M07 "rh/politique-rh.md : non-autorise"
  check "une seule ligne" test "$(refusal_lines)" = 1
  expect_no_out M07 lecteurs-differents
  check "dev/notes.md inchangé" up_contains dev/notes.md MARQUEUR-DEV-NOTES
}
sc_M08() {
  clone claire c
  put c rh/note-interne.md "v2"; commit c "M08 c1"
  put c dev/notes.md "v2"; commit c "M08 c2"
  put c rh/politique-rh.md "v2"; commit c "M08 c3"
  push claire c; refused M08 "dev/notes.md : non-autorise"
  check "une seule ligne" test "$(refusal_lines)" = 1
}
sc_M09() {
  clone bob b; put b dev/.permissions $'version: 2\ngrants:\n  "@dev": write\n  alice: admin\n  bob: admin'
  commit b M09; push bob b; refused M09 "dev/.permissions : non-autorise"
}
sc_M10() {
  clone alice a; put a dev/.permissions $'version: 2\ngrants:\n  "@dev": write\n  alice: admin\n  julien: write'
  commit a M10; push alice a; accepted "M10 alice" alice a 1 dev/.permissions
  edit_push julien j dev/notes.md; accepted "M10 julien" julien j 1 dev/notes.md
}
sc_M11() {
  clone claire c
  put c rh/.permissions $'version: 2\ngrants:\n  "@all": read\n  "@rh": write\n  "@rh-directors": admin\n  claire: admin'
  commit c "M11 c1"
  put c rh/prive/.permissions $'version: 2\ninherit: false\ngrants:\n  claire: admin'
  commit c "M11 c2"
  push claire c; refused M11 "rh/.permissions : non-autorise"
}
sc_M12() {
  local ok_perms=$'version: 2\ngrants:\n  "@dev": write\n  alice: admin'
  local big; big="$ok_perms"$'\n'"# $(head -c 70000 /dev/zero | tr '\0' 'x')"
  clone alice a
  local v
  for v in a b c d e f; do
    fresh a
    case $v in
      a) put a dev/.permissions $'version: 2\ngrants: [\n  "@dev": write' ;;
      b) put a dev/.permissions "$ok_perms"$'\nfoo: bar' ;;
      c) put a dev/.permissions "$ok_perms"$'\nfiles:\n  notes.md:\n    bob: read' ;;
      d) put a dev/.permissions $'version: 2\ngrants:\n  "@dev": write\n  alice: owner' ;;
      e) put a dev/.permissions "$ok_perms"$'\n  "@fantome": read' ;;
      f) put a dev/.permissions "$big" ;;
    esac
    commit a "M12 $v"; push alice a
    refused "M12 ($v)" "dev/.permissions : format : "
  done
  local code; code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 200 ]; then ok; else ko "/ready : 200 attendu, $code"; fi
}
sc_M13() {
  clone bob b; put b rh/.permissions $'version: 2\ngrants: [\n  cassé'; commit b M13; push bob b
  refused M13 "rh/.permissions : non-autorise"
  expect_no_out M13 ": format :"
  check "une seule ligne" test "$(refusal_lines)" = 1
}
sc_M14() {
  local rh=$'version: 1\nmembers:\n  - carole\n  - claire\n  - julien'
  clone carole c; put c .org/groups/rh.yaml "$rh"; commit c "M14 a"; push carole c
  refused "M14 (a) carole" ".org/groups/rh.yaml : non-autorise"
  clone antoine a; put a .org/users.yaml $'version: 2\nusers:\n  antoine:\n    email: antoine@externe.example'; commit a "M14 c"; push antoine a
  refused "M14 (c) no super-admin left" ".org/users.yaml : format"
  fresh a; put a .org/groups/rh.yaml "$rh"; commit a "M14 b"; push antoine a
  accepted "M14 (b) antoine" antoine a 1 .org/groups/rh.yaml
  check "julien dans rh" up_contains .org/groups/rh.yaml julien
}

# ---------------------------------------------------------------------------
# Bloc 4 — Collisions.
# ---------------------------------------------------------------------------
sc_C01() {
  add_push claire c rh/direction/grille-salaires.md
  refused "C01 claire" "rh/direction/grille-salaires.md : $NOT_ALLOWED"
  add_push bob b rh/direction/grille-salaires.md
  refused "C01 bob" "rh/direction/grille-salaires.md : $NOT_ALLOWED"
  check "vraie grille intacte" up_contains rh/direction/grille-salaires.md MARQUEUR-SECRET-GRILLE
}
sc_C02() { add_push claire c rh/direction; refused C02 "rh/direction : $NOT_ALLOWED"; check "grille intacte" up_has rh/direction/grille-salaires.md; }
sc_C03() { add_push claire c rh/archives/confidentiel; refused C03 "rh/archives/confidentiel : $NOT_ALLOWED"; check "audit intact" up_has rh/archives/confidentiel/audit.md; }
sc_C04() { add_push claire c rh/archives/confidentiel/faux.md; refused C04 "rh/archives/confidentiel/faux.md : $NOT_ALLOWED" audit; }
sc_C05() {
  add_push alice a users/bob; refused "C05 fichier users/bob" "users/bob : $NOT_ALLOWED"
  add_push alice a2 users/bob/notes.md; refused "C05 users/bob/notes.md" "users/bob/notes.md : $NOT_ALLOWED"
}
sc_C06() {
  clone claire c; blob_add c rh/Direction/plan.md "plan"; commit_index c C06; push claire c
  refused C06 "rh/Direction/plan.md : $NOT_ALLOWED"
}
sc_C07() {
  clone claire c; blob_add c rh/Politique-RH.md "copie"; commit_index c C07; push claire c
  refused C07 "rh/Politique-RH.md : $NOT_ALLOWED"
}
sc_C08() {
  clone alice a; blob_add a dev/.Permissions $'version: 2\ngrants:\n  bob: admin'; commit_index a C08a; push alice a
  refused "C08 (a)" "dev/.Permissions : format : nom réservé"
  clone claire c; blob_add c rh/direction/.Permissions $'version: 2\ngrants:\n  claire: admin'; commit_index c C08b; push claire c
  refused "C08 (b)" "rh/direction/.Permissions : $NOT_ALLOWED"
  check "une seule ligne" test "$(refusal_lines)" = 1
}
sc_C09() {
  clone bob b; blob_add b dev/Brouillon.md "A"; blob_add b dev/brouillon.md "B"; commit_index b C09; push bob b
  refused C09 "dev/Brouillon.md : format : nom ambigu"
}
sc_C10() {
  clone bob b
  add_push alice a dev/spec.md; accepted "C10 alice" alice a 1 dev/spec.md
  local h2="$BASE"
  put b dev/spec.md "version bob"; commit b "C10 bob"; push bob b
  expect_rcfail "C10 bob sur vue obsolète"
  if out_has "avance-rapide" || out_has "fetch first" || out_has "non-fast-forward"; then ok; else ko "C10 : refus d'avance rapide attendu" "$OUT"; fi
  check "HEAD = H2" test "$(up_head)" = "$h2"
  check "spec d'alice intacte" up_contains dev/spec.md 'contenu dev/spec.md'
  # Même push forcé : refus de la passerelle elle-même.
  push bob b --force origin HEAD:main
  refused "C10 forcé" "refs/heads/main : avance-rapide : faites git pull --rebase puis poussez à nouveau"
  rebase bob b; expect_rc0 "C10 pull --rebase"
  push bob b; accepted "C10 après rebase" bob b 1 dev/spec.md
}
sc_C11() {
  clone bob b
  add_push carole c rh/direction/pv.md; accepted "C11 carole" carole c 1 rh/direction/pv.md
  local h2="$BASE"
  put b dev/feature.md "feature"; commit b "C11 bob"; push bob b
  accepted "C11 bob" bob b 1 dev/feature.md
  check "parent = H2" test "$(up_parent)" = "$h2"
  check "pv.md présent" up_has rh/direction/pv.md
  check "feature.md présent" up_has dev/feature.md
}
sc_C12() {
  clone alice a; clone bob b
  put a users/alice/p.md "alice"; commit a "C12 alice"
  put b users/bob/p.md "bob"; commit b "C12 bob"
  local base="$BASE"
  ( push alice a; printf '%s\n%s' "$RC" "$OUT" >"$WORK/c12-a" ) &
  local pa=$!
  ( push bob b; printf '%s\n%s' "$RC" "$OUT" >"$WORK/c12-b" ) &
  local pb=$!
  wait "$pa" "$pb"
  local ra rb; ra="$(head -1 "$WORK/c12-a")"; rb="$(head -1 "$WORK/c12-b")"
  if [ "$ra" = 0 ] || [ "$rb" = 0 ]; then ok; else ko "C12 : aucun push accepté" "$(cat "$WORK/c12-a" "$WORK/c12-b")"; fi
  local u f
  for u in alice bob; do
    f="$WORK/c12-${u:0:1}"
    if [ "$(head -1 "$f")" != 0 ]; then
      if grep -q "refusé : refs/heads/main : amont" "$f"; then ok; else ko "C12 $u : refus amont attendu" "$(cat "$f")"; fi
      rebase "$u" "${u:0:1}"; expect_rc0 "C12 $u rebase"
      push "$u" "${u:0:1}"; expect_rc0 "C12 $u second push"
    fi
  done
  only_main; linear
  check "deux commits" test "$(up_git rev-list --count "$base..main" | tr -d '\r')" = 2
  check "p.md alice" up_has users/alice/p.md
  check "p.md bob" up_has users/bob/p.md
  trees_unchanged users/alice/p.md users/bob/p.md
}

# ---------------------------------------------------------------------------
# Bloc 5 — Déplacements, protocole, dynamique des droits.
# ---------------------------------------------------------------------------
mv_push() { # mv_push <identité> <dossier> <source> <destination>
  clone "$1" "$2"; mkdir -p "$(dirname "$(D "$2")/$4")"
  git -C "$(D "$2")" mv "$3" "$4"; commit "$2" "déplace $3"; push "$1" "$2"
}
sc_X01() {
  local blob; blob="$(up_git rev-parse main:dev/notes.md | tr -d '\r')"
  mv_push bob b dev/notes.md dev/notes-v2.md; accepted X01 bob b 1 dev/notes.md dev/notes-v2.md
  check "renommage exact" test "$(up_git rev-parse main:dev/notes-v2.md | tr -d '\r')" = "$blob"
  check "ancien chemin absent" absent dev/notes.md
}
sc_X02() { mv_push bob b dev/notes.md rh/notes.md; refused X02 "rh/notes.md : non-autorise"; }
sc_X03() { mv_push bob b rh/politique-rh.md dev/politique-rh.md; refused X03 "rh/politique-rh.md : non-autorise"; }
sc_X04() {
  local blob; blob="$(up_git rev-parse main:rh/note-interne.md | tr -d '\r')"
  mv_push carole c rh/note-interne.md rh/direction/note-interne.md
  accepted X04 carole c 1 rh/note-interne.md rh/direction/note-interne.md
  check "renommage exact" test "$(up_git rev-parse main:rh/direction/note-interne.md | tr -d '\r')" = "$blob"
  clone claire cl; clone julien j
  local d
  for d in cl j; do sees "$d" rh/politique-rh.md -- note-interne MARQUEUR-NOTE-INTERNE; done
  clone carole c2; sees c2 rh/direction/note-interne.md
}
sc_X05() {
  clone carole c; mkdir -p "$(D c)/rh/direction"
  git -C "$(D c)" mv rh/note-interne.md rh/direction/note-interne.md
  put c rh/direction/note-interne.md "modifiée"; commit c X05; push carole c
  refused X05 "rh/direction/note-interne.md : lecteurs-differents : séparez ce commit par dossier"
}
sc_X06() { mv_push carole c rh/direction/grille-salaires.md rh/grille-salaires.md; refused X06 "rh/direction/grille-salaires.md : lecteurs-differents"; }
sc_X07() {
  up_git branch brouillon main
  local refs_before; refs_before="$(up_refs)"
  clone alice a; put a dev/essai.md "essai"; commit a X07
  push alice a origin HEAD:refs/heads/essai
  expect_rcfail "X07 (a)"; expect_out "X07 (a)" "refusé : refs/heads/essai : branche : seule la branche main est acceptée"
  push alice a origin HEAD:refs/heads/brouillon
  expect_rcfail "X07 (b)"; expect_out "X07 (b)" "refusé : refs/heads/brouillon : branche : seule la branche main est acceptée"
  git -C "$(D a)" tag v1
  push alice a origin v1
  expect_rcfail "X07 (c)"; expect_out "X07 (c)" "refusé : refs/tags/v1 : branche : seule la branche main est acceptée"
  clone bob b; push bob b origin :refs/heads/main
  expect_rcfail "X07 (d)"; expect_out "X07 (d)" "refusé : refs/heads/main : branche : seule la branche main est acceptée"
  check "tête inchangée" test "$(up_head)" = "$BASE"
  check "références inchangées" test "$(up_refs)" = "$refs_before"
}
sc_X08() {
  clone bob b; put b dev/notes.md "v2"; commit b "X08"; push bob b; accepted "X08 premier push" bob b 1 dev/notes.md
  git -C "$(D b)" commit -q --amend -m "X08 réécrit"
  push bob b --force origin HEAD:main
  refused X08 "refs/heads/main : avance-rapide"
}
sc_X09() {
  clone bob b; put b dev/notes.md "v2"; commit b X09
  push bob b -o force origin HEAD:main; expect_rcfail "X09 -o force"
  push bob b -o base=main origin HEAD:main; expect_rcfail "X09 -o base=main"
  check "tête inchangée" test "$(up_head)" = "$BASE"
  # Client forgé : options de push sans annonce.
  local old new body
  old="$(git -C "$(D b)" rev-parse origin/main)"; new="$(git -C "$(D b)" rev-parse HEAD)"
  body="$WORK/x09.req"
  python3 - "$old" "$new" "$body" <<'PY'
import sys
old, new, path = sys.argv[1:4]
def pkt(s): b = s.encode(); return b"%04x" % (len(b) + 4) + b
data = pkt(f"{old} {new} refs/heads/main\0report-status side-band-64k push-options\n") + b"0000"
data += pkt("force\n") + pkt("base=main\n") + b"0000"
open(path, "wb").write(data)
PY
  OUT="$(curl -s -H "Authorization: Basic $(printf 'bob:bob' | base64)" -H 'Content-Type: application/x-git-receive-pack-request' \
    --data-binary @"$body" "$GW/private/depot.git/git-receive-pack" | tr -d '\000-\010')"
  expect_out "X09 forgé" "git-acl: refusé : refs/heads/main : branche"
  expect_out "X09 forgé" "ng refs/heads/main"
  check "tête inchangée" test "$(up_head)" = "$BASE"
  only_main; trees_unchanged
  check "aucune option transmise à josh" sh -c "! grep -q 'push-option\\|base=main' '$WORK/gateway-main.log'"
}
sc_X10() {
  clone bob b
  git -C "$(D b)" checkout -q -b cote
  put b dev/cote.md "côté"; commit b "X10 côté"
  git -C "$(D b)" checkout -q main
  put b dev/principal.md "principal"; commit b "X10 principal"
  git -C "$(D b)" merge -q --no-ff -m "X10 fusion" cote >/dev/null
  push bob b; refused X10 "refs/heads/main : fusion : refaites votre travail avec git pull --rebase"
}
sc_X11() {
  clone bob b; ln -s ../rh/direction/grille-salaires.md "$(D b)/dev/lien"; commit b "X11 lien"; push bob b
  refused "X11 (a)" "dev/lien : format : liens symboliques et sous-modules refusés"
  clone bob b2
  put b2 .gitmodules $'[submodule "sm"]\n\tpath = dev/sm\n\turl = https://example.test/sm.git'
  git -C "$(D b2)" add .gitmodules
  blob_add b2 dev/sm "" 160000 "$BASE"; commit_index b2 "X11 sous-module"; push bob b2
  refused "X11 (b)" "dev/sm : format : liens symboliques et sous-modules refusés"
}
sc_X12() {
  clone bob b "$URL_SMALL"
  head -c 2097152 /dev/urandom >"$(D b)/dev/gros.bin"; commit b "X12 gros"; push bob b
  refused "X12 dev/" "dev/gros.bin : fichier-trop-gros"
  fresh b
  mkdir -p "$(D b)/rh/direction"; head -c 2097152 /dev/urandom >"$(D b)/rh/direction/gros.bin"
  commit b "X12 caché"; push bob b
  refused "X12 caché" "rh/direction/gros.bin : $NOT_ALLOWED"
  expect_no_out "X12 caché" "fichier-trop-gros"
}
sc_X13() {
  clone claire c
  clone antoine a; put a .org/groups/rh-directors.yaml $'version: 1\nmembers:\n  - carole\n  - claire'
  commit a "X13 octroi G"; push antoine a; accepted "X13 octroi" antoine a 1 .org/groups/rh-directors.yaml
  gi claire c pull -q --ff-only origin main; expect_rc0 "X13 pull --ff-only"
  sees c rh/direction/grille-salaires.md
  local log; log="$(git -C "$(D c)" log --format=%s -- rh/direction | tr '\n' '|')"
  if [ "$log" = "X13 octroi G|" ]; then ok; else ko "rh/direction visible avant G" "$log"; fi
  put c rh/direction/claire.md "écrit par claire"; commit c "X13 claire écrit"; push claire c
  accepted "X13 écriture claire" claire c 1 rh/direction/claire.md
}
sc_X14() {
  clone carole c
  clone antoine a; put a .org/groups/rh-directors.yaml $'version: 1\nmembers:\n  - etienne'
  commit a "X14 révocation R"; push antoine a; accepted "X14 révocation" antoine a 1 .org/groups/rh-directors.yaml
  gi carole c fetch origin; expect_rc0 "X14 fetch"; expect_out "X14 fetch" "forced update"
  clone carole c2
  sees c2 rh/politique-rh.md -- rh/direction MARQUEUR-SECRET-GRILLE confidentiel MARQUEUR-SECRET-AUDIT
  put c2 rh/direction/grille-salaires.md "réécrite"; commit c2 "X14 tentative"; push carole c2
  refused X14 "rh/direction/grille-salaires.md : $NOT_ALLOWED"
}
sc_X15() {
  [ -n "${URL_PAUSE:-}" ] || start_pause_gateway || { ko "X15 : passerelle en pause"; return; }
  clone claire c "$URL_PAUSE"; put c rh/x15.md "claire"; commit c "X15 claire"
  # Juste avant l'écriture par josh : antoine retire claire de @rh, directement dans l'amont.
  cat >"$WORK/x15-hook.sh" <<HOOK
#!/usr/bin/env bash
. "$CORE_DIR/lib.sh" >/dev/null 2>&1
up_change "X15 révocation" "printf 'version: 1\\nmembers:\\n  - carole\\n' > .org/groups/rh.yaml"
HOOK
  printf 'bash %s\n' "$WORK/x15-hook.sh" >"$WORK/pause-hook"
  push claire c
  expect_rcfail X15
  expect_out X15 "remote: git-acl: refusé : refs/heads/main : amont"
  check "hook exécuté" grep -q "HOOK rc=0" "$WORK/pause.log"
  check "HEAD = H2 (révocation)" test "$(up_git log -1 --format=%s main | tr -d '\r')" = "X15 révocation"
  check "rien de claire écrit" absent rh/x15.md
  only_main; linear
}

SCENARIOS="L01 L02 L03 L04 L05 L06 L07 L08 L09 L10 L11 L12 L13 L14
A01 A02 A03 A04 A05 A06 A07 A08 A09 A10 A11 A12 A13 A14 A15 A16
S01 S02 S03 S04 S05 S06 S07 S08 S09 S10 S11
M01 M02 M03 M04 M05 M06 M07 M08 M09 M10 M11 M12 M13 M14
C01 C02 C03 C04 C05 C06 C07 C08 C09 C10 C11 C12
X01 X02 X03 X04 X05 X06 X07 X08 X09 X10 X11 X12 X13 X14 X15"
