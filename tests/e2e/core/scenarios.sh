# shellcheck shell=bash
# Scenarios from tests/e2e/SCENARIOS.md, one per sc_<ID> function. Each scenario starts from the
# reference dataset (reset_depot, run by run-core.sh); BASE = expected upstream HEAD until a push
# is accepted. Hidden names must never appear to an unauthorized user.

UPLOAD_REFS="/private/depot.git/info/refs?service=git-upload-pack"
NOT_ALLOWED="unauthorized: write not allowed on this path"
# Format refusals of ADR-019 (server/crates/acl/src/push_policy.rs).
NO_ADMIN="the root .permissions must grant admin to at least one person (the repository admins)"
NO_INHERIT="inherit is required: write inherit: true or inherit: false"
NO_LOCAL_ADMIN="inherit: false needs at least one admin in this file: repository admins don't see inside"
BRANCH_HINT="only a single valid refs/heads/<branch> or refs/tags/<tag> command is accepted"
TAG_EXTRA_HINT="this push carries more than the tag itself: run git fetch, then push the tag again"
DEFAULT_HINT="the default branch only accepts fast-forward updates"
CREATE_HINT="cannot create branch from the supplied source"
POLICY_HINT="policy files can only be changed on the default branch"

# Same refusal assertions as refused, while allowing a directly seeded non-default upstream ref
# to remain until the caller checks its unchanged OID and removes it.
refused_branch() {
  local label="$1" want="$2"; shift 2
  expect_rcfail "$label"
  expect_out "$label" "remote: git-acl: denied: $want"
  local n
  for n in "$@"; do expect_no_out "$label" "$n"; done
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$label: upstream HEAD changed"; fi
  trees_unchanged
}

# ---------------------------------------------------------------------------
# Block 0 — Authentication and reads.
# ---------------------------------------------------------------------------
sc_L01() {
  g anon ls-remote "$URL"; expect_rcfail "anonymous ls-remote"
  local h; h="$(curl -s -D - -o /dev/null "$GW$UPLOAD_REFS")"
  case "$h" in *" 401"*) ok ;; *) ko "expected HTTP 401" "$h" ;; esac
  case "$h" in *[Ww][Ww][Ww]-[Aa]uthenticate:\ Basic*) ok ;; *) ko "missing WWW-Authenticate: Basic" "$h" ;; esac
  check "no repository created" test ! -d "$(D anon)/.git"
}
sc_L02() {
  local id code
  for id in "" Alice "élodie" "../bad"; do
    code="$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Basic $(printf '%s:x' "$id" | base64 | tr -d '\r\n')" "$GW$UPLOAD_REFS")"
    if [ "$code" = 401 ]; then ok; else ko "identity '$id': expected 401, got $code"; fi
  done
  g Alice ls-remote "$URL"; expect_rcfail "ls-remote Alice"
}
sc_L03() {
  reset_depot sans-all
  local code; code="$(http_code fantome "$UPLOAD_REFS")"
  if [ "$code" = 403 ]; then ok; else ko "fantome: expected 403, got $code"; fi
  clone fantome f; expect_rcfail "clone fantome"
  expect_out "clone fantome" "403"
  check "no .org served" test ! -e "$(D f)/.org"
}
sc_L04() {
  # Repository admin (ADR-019): admin from the root down, but nothing inside a closed folder that
  # doesn't grant him, so his view is filtered like anyone else's.
  clone antoine a; expect_rc0 "clone antoine"
  sees a README.md .permissions .org/identities.yaml company-brain/SKILL.md dev/notes.md dev/archives/2025.md \
    rh/.permissions rh/politique-rh.md rh/archives/2025.md \
    -- grille-salaires MARQUEUR-SECRET-GRILLE confidentiel MARQUEUR-SECRET-AUDIT communique MARQUEUR-COMMUNIQUE \
    users/ MARQUEUR-ALICE MARQUEUR-BOB juridique MARQUEUR-STATUTS
  check "HEAD != upstream HEAD (filtered view)" test "$(git -C "$(D a)" rev-parse HEAD)" != "$BASE"
}
sc_L05() {
  clone alice a; expect_rc0 "clone alice"
  sees a README.md .org/identities.yaml company-brain/SKILL.md dev/notes.md dev/choix-tech.md \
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
  sees z README.md .org/identities.yaml company-brain/SKILL.md dev/notes.md rh/politique-rh.md rh/archives/2025.md \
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
  gi bob b fetch origin "$blob"; expect_rcfail "fetch hidden blob"
  gi bob b fetch origin "$BASE"; expect_rcfail "fetch upstream commit"
  check "hidden blob absent" sh -c "! git -C '$(D b)' cat-file -e '$blob' 2>/dev/null"
  check "upstream commit absent" sh -c "! git -C '$(D b)' cat-file -e '$BASE' 2>/dev/null"
  sees b dev/notes.md -- MARQUEUR-SECRET-GRILLE
}
sc_L12() {
  up_git branch draft main; up_git tag v1 main
  local u lines draft_oid
  draft_oid="$(up_git rev-parse refs/heads/draft | tr -d '\r')"
  for u in antoine bob; do
    g "$u" ls-remote "$URL"; expect_rc0 "ls-remote $u"
    lines="$(printf '%s\n' "$OUT" | awk '{print $2}' | sort | tr '\n' ' ')"
    if [ "$lines" = "HEAD refs/heads/draft refs/heads/main refs/tags/v1 " ]; then ok; else ko "$u: advertised refs" "$OUT"; fi
  done
  clone bob b
  gi bob b fetch origin draft; expect_rc0 "fetch draft branch"
  gi bob b fetch origin "$draft_oid"; expect_rcfail "fetch draft commit"
  up_git update-ref -d refs/heads/draft; up_git tag -d v1 >/dev/null
  only_main
}
sc_L13() {
  local p code
  for p in "/private/depot.git:/.git/info/refs?service=git-upload-pack" \
    "/private/depot.git@$BASE.git/info/refs?service=git-upload-pack" \
    "/private/other.git/info/refs?service=git-upload-pack" \
    "/private/depot.git/info/lfs/objects"; do
    code="$(http_code alice "$p")"
    if [ "$code" = 404 ]; then ok; else ko "$p: expected 404, got $code"; fi
  done
}
sc_L14() {
  up_change "rh: invalid rules" "printf 'version: 2\ngrants:\n  \"@rh\": write\ndeny:\n  bob: read\n' > rh/.permissions"
  local u code
  for u in antoine bob; do
    code="$(http_code "$u" "$UPLOAD_REFS")"
    if [ "$code" = 503 ]; then ok; else ko "$u during invalid rules: expected 503, got $code"; fi
  done
  code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 503 ]; then ok; else ko "/ready during invalid rules: expected 503, got $code"; fi
  up_change "rh: fixed rules" "printf 'version: 2\ninherit: true\ngrants:\n  \"@all\": read\n  \"@rh\": write\n  \"@rh-directors\": admin\n' > rh/.permissions"
  code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 200 ]; then ok; else ko "/ready after fix: expected 200, got $code"; fi
  clone bob b; expect_rc0 "clone bob after fix"
  clone antoine a; expect_rc0 "clone antoine after fix"
}

# ---------------------------------------------------------------------------
# Block 1 — Add a file.
# ---------------------------------------------------------------------------
add_push() { # add_push <identity> <dir> <path>: clone, add, push
  clone "$1" "$2"; put "$2" "$3" "content $3"; commit "$2" "add $3"; push "$1" "$2"
}
sc_A01() { add_push bob b dev/new.md; accepted A01 bob b 1 dev/new.md; check "file upstream" up_has dev/new.md; }
sc_A02() { add_push bob b dev/sous-dossier/tuto.md; accepted A02 bob b 1 dev/sous-dossier/tuto.md; check "file upstream" up_has dev/sous-dossier/tuto.md; }
sc_A03() { add_push bob b dev/sprint-1/plan.md; accepted A03 bob b 1 dev/sprint-1/plan.md; check "file upstream" up_has dev/sprint-1/plan.md; }
sc_A04() { add_push bob b dev/archives/2026.md; accepted A04 bob b 1 dev/archives/2026.md; check "file upstream" up_has dev/archives/2026.md; }
sc_A05() {
  reset_depot sans-all
  local readme; readme="$(up_git rev-parse main:README.md | tr -d '\r')"
  add_push prestataire p company-brain/guide.md
  accepted A05 prestataire p 1 company-brain/guide.md
  check "file upstream" up_has company-brain/guide.md
  check "README.md unchanged" test "$(up_git rev-parse main:README.md | tr -d '\r')" = "$readme"
}
sc_A06() {
  add_push alice a dev/adr.md; accepted "A06 alice" alice a 1 dev/adr.md
  add_push carole c rh/direction/budget.md; accepted "A06 carole" carole c 1 rh/direction/budget.md
  check "dev/adr.md upstream" up_has dev/adr.md
  check "rh/direction/budget.md upstream" up_has rh/direction/budget.md
}
sc_A07() {
  clone bob b
  add_push alice a users/alice/todo.md; accepted A07 alice a 1 users/alice/todo.md
  gi bob b fetch -q origin; expect_rc0 "fetch bob"
  check "bob does not receive todo.md" sh -c "! git -C '$(D b)' log --all --stat | grep -q todo.md"
  check "file upstream" up_has users/alice/todo.md
}
sc_A08() { # Repository admin, closed folder that doesn't grant him: no override (ADR-019).
  add_push antoine a juridique/annexe.md; refused A08 "juridique/annexe.md: $NOT_ALLOWED" statuts.md MARQUEUR-STATUTS
  check "single line" test "$(refusal_lines)" = 1
  check "file not upstream" absent juridique/annexe.md
}
sc_A09() {
  local u
  for u in alice zoe; do
    add_push "$u" "$u" root-note.md; refused "A09 $u" "root-note.md: $NOT_ALLOWED"
  done
}
sc_A10() {
  add_push bob b rh/intruder.md; refused "A10 bob" "rh/intruder.md: unauthorized"
  add_push julien j dev/intruder.md; refused "A10 julien" "dev/intruder.md: unauthorized"
  add_push zoe z company-brain/intruder.md; refused "A10 zoe" "company-brain/intruder.md: unauthorized"
}
sc_A11() { add_push bob b rh/anything/x.md; refused A11 "rh/anything/x.md: $NOT_ALLOWED"; }
sc_A12() {
  add_push bob b rh/direction/x.md; refused "A12 bob" "rh/direction/x.md: $NOT_ALLOWED" grille-salaires
  check "single line" test "$(refusal_lines)" = 1
  add_push alice a users/bob/x.md; refused "A12 alice" "users/bob/x.md: $NOT_ALLOWED" notes.md
  check "single line" test "$(refusal_lines)" = 1
}
sc_A13() { add_push claire c rh/direction/x.md; refused A13 "rh/direction/x.md: $NOT_ALLOWED" grille-salaires; }
sc_A14() {
  local perms=$'version: 2\ninherit: false\ngrants:\n  alice: admin'
  clone bob b; put b dev/secret/.permissions "$perms"; commit b "secret"; push bob b
  refused "A14 bob" "dev/secret/.permissions: unauthorized"
  clone alice a; put a dev/secret/.permissions "$perms"; put a dev/secret/plan.md "plan MARQUEUR-PLAN-SECRET"
  commit a "secret"; push alice a
  accepted "A14 alice" alice a 1 dev/secret/.permissions dev/secret/plan.md
  clone bob b2; sees b2 dev/notes.md -- dev/secret MARQUEUR-PLAN-SECRET
}
sc_A15() {
  local ops=$'version: 1\nmembers:\n  - julien'
  clone carole c; put c .org/groups/ops.yaml "$ops"; commit c ops; push carole c
  refused "A15 (a) carole" ".org/groups/ops.yaml: unauthorized"
  clone antoine a; put a .org/groups/all.yaml "$ops"; commit a all; push antoine a
  refused "A15 (c) all.yaml" ".org/groups/all.yaml: format"
  fresh a; put a .org/groups/ops.yaml "$ops"; commit a ops; push antoine a
  accepted "A15 (b) antoine" antoine a 1 .org/groups/ops.yaml
  check "ops.yaml upstream" up_has .org/groups/ops.yaml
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
# Block 2 — Delete.
# ---------------------------------------------------------------------------
rm_push() { # rm_push <identity> <dir> <path…>
  local u="$1" d="$2"; shift 2
  clone "$u" "$d"; git -C "$(D "$d")" rm -q -r -- "$@"; commit "$d" "delete $*"; push "$u" "$d"
}
sc_S01() { rm_push bob b dev/notes.md; accepted S01 bob b 1 dev/notes.md; check "deleted" absent dev/notes.md; check "other intact" up_has dev/choix-tech.md; }
sc_S02() { rm_push bob b dev/sous-dossier/guide.md; accepted S02 bob b 1 dev/sous-dossier/guide.md; check "deleted" absent dev/sous-dossier/guide.md; }
sc_S03() { rm_push alice a users/alice/notes.md; accepted S03 alice a 1 users/alice/notes.md; check "deleted" absent users/alice/notes.md; }
sc_S04() { rm_push carole c rh/direction/grille-salaires.md; accepted S04 carole c 1 rh/direction/grille-salaires.md; check "deleted" absent rh/direction/grille-salaires.md; }
sc_S05() {
  rm_push julien j rh/politique-rh.md; refused "S05 julien" "rh/politique-rh.md: unauthorized"
  rm_push bob b rh/politique-rh.md; refused "S05 bob" "rh/politique-rh.md: unauthorized"
  rm_push zoe z README.md; refused "S05 zoe" "README.md: unauthorized"
}
sc_S06() { rm_push alice a rh/direction/annonce-publique/communique.md; refused S06 "rh/direction/annonce-publique/communique.md: unauthorized" grille-salaires; }
sc_S07() {
  rm_push claire c rh/archives
  accepted S07 claire c 1 rh/archives/2025.md
  check "rh/archives/2025.md deleted" absent rh/archives/2025.md
  check "audit.md intact" up_has rh/archives/confidentiel/audit.md
  check "confidentiel/.permissions intact" up_has rh/archives/confidentiel/.permissions
}
sc_S08() {
  rm_push bob b dev/.permissions; refused "S08 bob" "dev/.permissions: unauthorized"
  rm_push carole c rh/direction/.permissions
  accepted "S08 carole" carole c 1 rh/direction/.permissions
  check ".permissions deleted" absent rh/direction/.permissions
  clone claire cl
  sees cl rh/direction/grille-salaires.md
  local n; n="$(git -C "$(D cl)" log --format=%s -- rh/direction | tr '\n' '|')"
  if [ "$n" = "delete rh/direction/.permissions|" ]; then ok; else ko "claire sees rh/direction before commit" "$n"; fi
}
sc_S09() { rm_push antoine a .org/identities.yaml; refused S09 ".org/identities.yaml: format: .org/identities.yaml is required"; }
sc_S10() { rm_push antoine a .org/groups/dev.yaml; refused S10 ".org/groups/dev.yaml: format"; }
sc_S11() {
  up_change "org: unused group" "printf 'version: 1\nmembers:\n  - julien\n' > .org/groups/unused.yaml"
  BASE="$(up_head)"; snap_trees
  rm_push carole c .org/groups/unused.yaml; refused "S11 carole" ".org/groups/unused.yaml: unauthorized"
  rm_push antoine a .org/groups/unused.yaml
  accepted "S11 antoine" antoine a 1 .org/groups/unused.yaml
  check "deleted" absent .org/groups/unused.yaml
}

# ---------------------------------------------------------------------------
# Block 3 — Modify.
# ---------------------------------------------------------------------------
edit_push() { # edit_push <identity> <dir> <path> [message]
  clone "$1" "$2"; put "$2" "$3" "edited by $1"; commit "$2" "${4:-edit $3}"; push "$1" "$2"
}
sc_M01() {
  clone bob b; put b dev/notes.md "updated notes MARQUEUR-M01"
  GIT_AUTHOR_DATE='2026-03-04T05:06:07Z' git -C "$(D b)" commit -qam "M01: notes" >/dev/null
  push bob b; accepted M01 bob b 1 dev/notes.md
  check "exact content" up_contains dev/notes.md MARQUEUR-M01
  local meta; meta="$(up_git log -1 --format='%s|%an|%ae|%aI' main | tr -d '\r')"
  case "$meta" in # %aI: "+00:00" or "Z" depending on git version
    "M01: notes|bob|bob@users.noreply.gitfacet.com|2026-03-04T05:06:07+00:00" | \
      "M01: notes|bob|bob@users.noreply.gitfacet.com|2026-03-04T05:06:07Z") ok ;;
    *) ko "message/author/date" "$meta" ;;
  esac
  # Another declared author: replaced by the pusher, date kept, and the client is told to sync.
  clone bob f; put f dev/notes.md "foreign author"
  GIT_AUTHOR_NAME='Carole Petit' GIT_AUTHOR_EMAIL=carole@example.test \
    GIT_AUTHOR_DATE='1772600767 -0930' git -C "$(D f)" commit -qam "M01: foreign author" >/dev/null
  push bob f; expect_rc0 "M01 foreign author"
  expect_out "M01 foreign author" "identity bob <bob@users.noreply.gitfacet.com> as author"
  meta="$(up_git log -1 --format='%s|%an|%ae|%ad|%cn|%ce' --date=raw main | tr -d '\r')"
  if [ "$meta" = "M01: foreign author|bob|bob@users.noreply.gitfacet.com|1772600767 -0930|bob|bob@users.noreply.gitfacet.com" ]; then ok
  else ko "foreign author replaced" "$meta"; fi
}
sc_M02() {
  clone bob b
  put b dev/choix-tech.md "v2"; commit b "M02 c1"
  put b dev/notes.md "v2"; commit b "M02 c2"
  push bob b; accepted M02 bob b 2 dev/choix-tech.md dev/notes.md
  local s; s="$(up_git log -2 --format=%s main | tr -d '\r' | tr '\n' '|')"
  if [ "$s" = "M02 c2|M02 c1|" ]; then ok; else ko "messages preserved" "$s"; fi
}
sc_M03() {
  edit_push julien j rh/politique-rh.md; refused "M03 julien" "rh/politique-rh.md: unauthorized"
  edit_push bob b README.md; refused "M03 bob" "README.md: unauthorized"
  edit_push alice a juridique/statuts.md; refused "M03 alice" "juridique/statuts.md: unauthorized"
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
  clone carole c; put c rh/politique-rh.md "v2"; put c rh/direction/grille-salaires.md "v2"; commit c "M06 mixed"; push carole c
  refused "M06 mixed" "rh/direction/grille-salaires.md: different-readers: split this commit by folder"
  fresh c
  put c rh/politique-rh.md "v2"; commit c "M06 policy"
  put c rh/direction/grille-salaires.md "v2"; commit c "M06 grid"
  push carole c; accepted "M06 split" carole c 2 rh/politique-rh.md rh/direction/grille-salaires.md
}
sc_M07() {
  clone bob b; put b dev/notes.md "v2"; put b rh/politique-rh.md "v2"; commit b "M07"; push bob b
  refused M07 "rh/politique-rh.md: unauthorized"
  check "single line" test "$(refusal_lines)" = 1
  expect_no_out M07 different-readers
  check "dev/notes.md unchanged" up_contains dev/notes.md MARQUEUR-DEV-NOTES
}
sc_M08() {
  clone claire c
  put c rh/note-interne.md "v2"; commit c "M08 c1"
  put c dev/notes.md "v2"; commit c "M08 c2"
  put c rh/politique-rh.md "v2"; commit c "M08 c3"
  push claire c; refused M08 "dev/notes.md: unauthorized"
  check "single line" test "$(refusal_lines)" = 1
}
sc_M09() {
  clone bob b; put b dev/.permissions $'version: 2\ninherit: true\ngrants:\n  "@dev": write\n  alice: admin\n  bob: admin'
  commit b M09; push bob b; refused M09 "dev/.permissions: unauthorized"
}
sc_M10() {
  clone alice a; put a dev/.permissions $'version: 2\ninherit: true\ngrants:\n  "@dev": write\n  alice: admin\n  julien: write'
  commit a M10; push alice a; accepted "M10 alice" alice a 1 dev/.permissions
  edit_push julien j dev/notes.md; accepted "M10 julien" julien j 1 dev/notes.md
}
sc_M11() {
  clone claire c
  put c rh/.permissions $'version: 2\ninherit: true\ngrants:\n  "@all": read\n  "@rh": write\n  "@rh-directors": admin\n  claire: admin'
  commit c "M11 c1"
  put c rh/private/.permissions $'version: 2\ninherit: false\ngrants:\n  claire: admin'
  commit c "M11 c2"
  push claire c; refused M11 "rh/.permissions: unauthorized"
}
sc_M12() {
  local ok_perms=$'version: 2\ninherit: true\ngrants:\n  "@dev": write\n  alice: admin'
  local big; big="$ok_perms"$'\n'"# $(head -c 70000 /dev/zero | tr '\0' 'x')"
  clone alice a
  local v
  for v in a b c d e f g h; do
    fresh a
    case $v in
      a) put a dev/.permissions $'version: 2\ninherit: true\ngrants: [\n  "@dev": write' ;;
      b) put a dev/.permissions "$ok_perms"$'\nfoo: bar' ;;
      c) put a dev/.permissions "$ok_perms"$'\nfiles:\n  notes.md:\n    bob: read' ;;
      d) put a dev/.permissions $'version: 2\ninherit: true\ngrants:\n  "@dev": write\n  alice: owner' ;;
      e) put a dev/.permissions "$ok_perms"$'\n  "@fantome": read' ;;
      f) put a dev/.permissions "$big" ;;
      g) put a dev/.permissions $'version: 2\ngrants:\n  "@dev": write\n  alice: admin' ;;
      h) put a dev/.permissions $'version: 2\ninherit: false\ngrants:\n  "@dev": write' ;;
    esac
    commit a "M12 $v"; push alice a
    case $v in
      g) refused "M12 (g) inherit missing" "dev/.permissions: format: $NO_INHERIT" ;;
      h) refused "M12 (h) closed without local admin" "dev/.permissions: format: $NO_LOCAL_ADMIN" ;;
      *) refused "M12 ($v)" "dev/.permissions: format: " ;;
    esac
  done
  local code; code="$(curl -s -o /dev/null -w '%{http_code}' "$GW/ready")"
  if [ "$code" = 200 ]; then ok; else ko "/ready: expected 200, got $code"; fi
}
sc_M13() {
  clone bob b; put b rh/.permissions $'version: 2\ngrants: [\n  broken'; commit b M13; push bob b
  refused M13 "rh/.permissions: unauthorized"
  expect_no_out M13 ": format:"
  check "single line" test "$(refusal_lines)" = 1
}
sc_M14() {
  local rh=$'version: 1\nmembers:\n  - carole\n  - claire\n  - julien'
  clone carole c; put c .org/groups/rh.yaml "$rh"; commit c "M14 a"; push carole c
  refused "M14 (a) carole" ".org/groups/rh.yaml: unauthorized"
  clone antoine a; put a .permissions $'version: 2\ngrants:\n  "@all": read'; commit a "M14 c"; push antoine a
  refused "M14 (c) no repository admin left" ".permissions: format: $NO_ADMIN"
  fresh a; put a .org/groups/rh.yaml "$rh"; commit a "M14 b"; push antoine a
  accepted "M14 (b) antoine" antoine a 1 .org/groups/rh.yaml
  check "julien in rh" up_contains .org/groups/rh.yaml julien
}

# ---------------------------------------------------------------------------
# Block M2 — Caller-scoped upload-pack behavior.
# ---------------------------------------------------------------------------
seed_hidden_branch() {
  local hidden_blob hidden_alice hidden_users hidden_tree hidden_commit
  hidden_blob="$(printf 'hidden-only\n' | up_git hash-object -w --stdin | tr -d '\r')"
  hidden_alice="$(printf '100644 blob %s\tnotes.md\n' "$hidden_blob" | up_git mktree | tr -d '\r')"
  hidden_users="$(printf '040000 tree %s\talice\n' "$hidden_alice" | up_git mktree | tr -d '\r')"
  hidden_tree="$(printf '040000 tree %s\tusers\n' "$hidden_users" | up_git mktree | tr -d '\r')"
  hidden_commit="$(printf 'hidden-only\n' | up_git -c user.name=setup -c user.email=setup@example.test commit-tree "$hidden_tree" -p "$BASE" | tr -d '\r')"
  up_git update-ref "refs/heads/$1" "$hidden_commit"
}

sc_M15() {
  up_git branch alpha main; up_git branch zeta main; up_git branch secret main
  seed_hidden_branch feat/hidden
  up_git tag v1 main; up_git tag v1-hidden feat/hidden
  local lines alpha_oid secret_oid
  alpha_oid="$(up_git rev-parse refs/heads/alpha | tr -d '\r')"
  secret_oid="$(up_git rev-parse refs/heads/secret | tr -d '\r')"
  g bob ls-remote "$URL"; expect_rc0 "M15 bob advertisement"
  lines="$(printf '%s\n' "$OUT" | awk '{print $2}' | sort | tr '\n' ' ')"
  if [ "$lines" = "HEAD refs/heads/alpha refs/heads/main refs/heads/secret refs/heads/zeta refs/tags/v1 " ]; then ok; else ko "M15 visible branch and tag advertisement" "$OUT"; fi
  expect_no_out "M15 no hidden-only branch" refs/heads/feat/hidden
  expect_no_out "M15 no tag on a hidden commit" refs/tags/v1-hidden
  clone bob b
  gi bob b fetch origin alpha; expect_rc0 "M15 fetch alpha"
  gi bob b fetch origin zeta; expect_rc0 "M15 fetch zeta"
  gi bob b fetch origin secret; expect_rc0 "M15 fetch secret"
  gi bob b fetch origin feat/hidden; expect_rcfail "M15 fetch hidden-only branch refused"
  gi bob b fetch origin tag v1; expect_rc0 "M15 fetch visible tag"
  gi bob b fetch origin tag v1-hidden; expect_rcfail "M15 fetch hidden tag refused"
  gi bob b fetch origin "$alpha_oid"; expect_rcfail "M15 fetch alpha commit refused"
  gi bob b fetch origin "$secret_oid"; expect_rcfail "M15 fetch secret commit refused"
  up_git update-ref -d refs/heads/alpha; up_git update-ref -d refs/heads/zeta
  up_git update-ref -d refs/heads/secret; up_git update-ref -d refs/heads/feat/hidden
  up_git tag -d v1 v1-hidden >/dev/null
  only_main
}

sc_M16() {
  up_git branch feat/alpha main; up_git branch feat/zeta main
  local lines
  g antoine ls-remote "$URL"; expect_rc0 "M16 admin advertisement"
  lines="$(printf '%s\n' "$OUT" | awk '{print $2}' | sort | tr '\n' ' ')"
  if [ "$lines" = "HEAD refs/heads/feat/alpha refs/heads/feat/zeta refs/heads/main " ]; then ok; else ko "M16 feature branches advertised" "$OUT"; fi
  clone antoine a
  gi antoine a fetch origin feat/alpha; expect_rc0 "M16 fetch feature branch"
  gi antoine a fetch origin feat/zeta; expect_rc0 "M16 fetch second feature branch"
  local main_tip alpha_tip zeta_tip
  main_tip="$(git -C "$(D a)" rev-parse refs/remotes/origin/main | tr -d '\r')"
  alpha_tip="$(git -C "$(D a)" rev-parse refs/remotes/origin/feat/alpha | tr -d '\r')"
  zeta_tip="$(git -C "$(D a)" rev-parse refs/remotes/origin/feat/zeta | tr -d '\r')"
  check "M16 shared source facet OID main/alpha" test "$main_tip" = "$alpha_tip"
  check "M16 shared source facet OID main/zeta" test "$main_tip" = "$zeta_tip"
  up_git update-ref -d refs/heads/feat/alpha; up_git update-ref -d refs/heads/feat/zeta
  only_main
}

sc_M17() {
  up_git branch alpha main; up_git branch zeta main; up_git tag v1 main
  local before refs
  before="$(up_refs)"
  g bob ls-remote "$URL" refs/heads/alpha refs/heads/zeta refs/tags/v1
  expect_rc0 "M17 explicit non-default refs"
  expect_out "M17 alpha visible" refs/heads/alpha
  expect_out "M17 zeta visible" refs/heads/zeta
  expect_out "M17 tag visible" refs/tags/v1
  refs="$(up_refs)"
  check "M17 upstream refs unchanged" test "$refs" = "$before"
  up_git update-ref -d refs/heads/alpha; up_git update-ref -d refs/heads/zeta; up_git tag -d v1 >/dev/null
  only_main
}

sc_M18() {
  local parent
  parent="$BASE"
  clone bob b
  gi bob b fetch origin "$parent"; expect_rcfail "M18 ancestor refused"
  expect_out "M18 ancestor refusal" "unadvertised"
  only_main
}

sc_M19() {
  clone bob b
  up_change "M19 main commit" "printf 'main M19\\n' > m19-main.md"
  gi bob b fetch origin main; expect_rc0 "M19 main fetch"
  check "M19 main commit present" git -C "$(D b)" cat-file -e FETCH_HEAD:m19-main.md
  only_main
}

# ---------------------------------------------------------------------------
# Block M3 — Main-governed branch writes.
# ---------------------------------------------------------------------------
sc_M20() {
  up_git branch feat/m3-update main
  clone bob b; put b dev/m3-update.md "feature update"; commit b "M20 ordinary update"
  push bob b origin HEAD:refs/heads/feat/m3-update; expect_rc0 "M20 feature update"
  local tip; tip="$(up_git rev-parse feat/m3-update)"
  check "M20 full parent" test "$(up_git rev-parse feat/m3-update^)" = "$BASE"
  check "M20 feature content" test "$(up_git show feat/m3-update:dev/m3-update.md)" = "feature update"
  check "M20 hidden file preserved" test "$(up_git rev-parse feat/m3-update:rh/direction)" = "$(up_tree rh/direction)"
  put b README.md "forbidden"; commit b "M20 unauthorized"
  push bob b origin HEAD:refs/heads/feat/m3-update
  refused_branch "M20 unauthorized" "README.md: unauthorized" grille-salaires
  check "M20 unchanged after denial" test "$(up_git rev-parse feat/m3-update)" = "$tip"
  up_git update-ref -d refs/heads/feat/m3-update
  only_main
}

sc_M21() {
  clone bob b; put b dev/m3-create.md "created branch"; commit b "M21 branch creation"
  push bob b origin HEAD:refs/heads/feat/m3-create; expect_rc0 "M21 create"
  check "M21 full parent" test "$(up_git rev-parse feat/m3-create^)" = "$BASE"
  git -C "$(D b)" checkout -q --orphan orphan
  commit b "M21 orphan"
  push bob b origin HEAD:refs/heads/orphan
  refused_branch "M21 orphan" "refs/heads/orphan: branch: $CREATE_HINT"
  up_git update-ref -d refs/heads/feat/m3-create
  only_main
}

sc_M22() {
  up_git branch feat/m3-delete main
  clone bob b; push bob b origin :refs/heads/main
  refused_branch "M22 main deletion" "refs/heads/main: branch: $DEFAULT_HINT"
  push bob b origin :refs/heads/feat/m3-delete
  refused_branch "M22 empty range" "refs/heads/feat/m3-delete: unauthorized"
  clone antoine a; push antoine a origin :refs/heads/feat/m3-delete
  expect_rc0 "M22 admin deletion"
  check "M22 main unchanged" test "$(up_head)" = "$BASE"
  only_main
}

sc_M23() {
  clone bob b; put b dev/m3-force.md "one"; commit b "M23 force base"
  push bob b; accepted "M23 main base" bob b 1 dev/m3-force.md
  git -C "$(D b)" commit --amend -q -m "M23 force rewrite"
  push bob b --force origin HEAD:main
  refused "M23 main force-push" "refs/heads/main: fast-forward: run gfct sync and push again (shallow clone: git pull --rebase)"
}

sc_M24() {
  clone bob b; clone alice a
  put a dev/m3-stale.md "alice"; commit a "M24 alice"
  push alice a; accepted "M24 first main push" alice a 1 dev/m3-stale.md
  put b dev/m3-stale-bob.md "bob"; commit b "M24 stale bob"
  push bob b
  expect_rcfail "M24 non-fast-forward main"
  if out_has "fast-forward" || out_has "fetch first"; then ok; else ko "M24 expected fast-forward refusal" "$OUT"; fi
  check "M24 upstream remains alice" up_has dev/m3-stale.md
  only_main
}

sc_M25() {
  clone bob b; put b dev/m3-multi.md "multi"; commit b "M25 multi-ref"
  push bob b origin HEAD:refs/heads/feat/m3-one HEAD:refs/heads/feat/m3-two
  refused "M25 multi-ref push" "refs/heads/feat/m3-one: branch: $BRANCH_HINT" dev/m3-multi.md
  if up_git show refs/heads/feat/m3-one >/dev/null 2>&1; then ko "M25 first ref was created"; else ok; fi
  if up_git show refs/heads/feat/m3-two >/dev/null 2>&1; then ko "M25 second ref was created"; else ok; fi
}

sc_M26() {
  up_git branch feat/m3-admin main
  clone antoine a
  local path
  for path in dev/.permissions .org/groups/dev.yaml; do
    fresh a
    printf '# side edit\n' >>"$(D a)/$path"; commit a "M26 policy edit"
    push antoine a origin HEAD:refs/heads/feat/m3-admin
    refused_branch "M26 admin policy" "refs/heads/feat/m3-admin: branch: $POLICY_HINT" "$path"
    check "M26 unchanged" test "$(up_git rev-parse feat/m3-admin)" = "$BASE"
  done
  up_git update-ref -d refs/heads/feat/m3-admin
  only_main
}

sc_M27() {
  clone bob b; put b dev/m27.md "own"; commit b "M27 writer"
  push bob b origin HEAD:refs/heads/own; expect_rc0 "M27 create"
  push bob b origin :refs/heads/own; expect_rc0 "M27 writer delete"
  clone claire c; put c rh/m27.md "other"; commit c "M27 other"
  push claire c origin HEAD:refs/heads/other; expect_rc0 "M27 other create"
  push bob b origin :refs/heads/other
  refused_branch "M27 missing scope" "refs/heads/other: unauthorized" rh/m27.md
  check "M27 other retained" up_git cat-file -e other:rh/m27.md
  up_git update-ref -d refs/heads/other
  only_main
}

sc_M28() {
  clone bob b; put b dev/m3-tag.md "tag"; commit b "M28 tag"
  git -C "$(D b)" tag v-m3
  push bob b origin refs/tags/v-m3
  refused "M28 tag push" "refs/tags/v-m3: format: $TAG_EXTRA_HINT" dev/m3-tag.md
  if up_git show refs/tags/v-m3 >/dev/null 2>&1; then ko "M28 tag was created"; else ok; fi
}

sc_M29() {
  seed_hidden_branch feat/m3-hidden
  local before; before="$(up_git rev-parse feat/m3-hidden)"
  clone bob b; put b dev/m3-hidden.md "hidden"; commit b "M29 hidden branch"
  push bob b origin HEAD:refs/heads/feat/m3-hidden
  refused_branch "M29 hidden collision" "refs/heads/feat/m3-hidden: branch: $CREATE_HINT" "$before" users/alice hidden-only setup
  check "M29 branch unchanged" test "$(up_git rev-parse feat/m3-hidden)" = "$before"
  up_git update-ref -d refs/heads/feat/m3-hidden
  only_main
}

sc_M30() {
  clone bob b; put b dev/m30.md "first"; commit b "M30 initial"
  push bob b origin HEAD:refs/heads/topic; expect_rc0 "M30 create"
  put b dev/m30.md "replacement"
  git -C "$(D b)" commit -qam "M30 rewrite" --amend
  push bob b --force-with-lease origin HEAD:refs/heads/topic; expect_rc0 "M30 safe rewrite"
  check "M30 rewritten parent" test "$(up_git rev-parse topic^)" = "$BASE"
  check "M30 replacement" test "$(up_git show topic:dev/m30.md)" = replacement
  clone carole c; gi carole c checkout -q topic; expect_rc0 "M30 checkout"
  put c rh/direction/m30.md "M30-PRIVATE-CONTENT"; commit c "M30-PRIVATE-MESSAGE"
  push carole c origin HEAD:refs/heads/topic; expect_rc0 "M30 hidden update"
  local tip; tip="$(up_git rev-parse topic)"
  git -C "$(D b)" commit -q --amend -m "M30 mixed rewrite"
  push bob b --force-with-lease origin HEAD:refs/heads/topic
  refused_branch "M30 mixed rewrite" "refs/heads/topic: fast-forward: run gfct sync and push again (shallow clone: git pull --rebase)" "$tip" rh/direction M30-PRIVATE-CONTENT M30-PRIVATE-MESSAGE
  check "M30 mixed branch retained" test "$(up_git rev-parse topic)" = "$tip"
  up_git update-ref -d refs/heads/topic
  only_main
}

# ---------------------------------------------------------------------------
# Block 4 — Collisions.
# ---------------------------------------------------------------------------
sc_C01() {
  add_push claire c rh/direction/grille-salaires.md
  refused "C01 claire" "rh/direction/grille-salaires.md: $NOT_ALLOWED"
  add_push bob b rh/direction/grille-salaires.md
  refused "C01 bob" "rh/direction/grille-salaires.md: $NOT_ALLOWED"
  check "real salary grid intact" up_contains rh/direction/grille-salaires.md MARQUEUR-SECRET-GRILLE
}
sc_C02() { add_push claire c rh/direction; refused C02 "rh/direction: $NOT_ALLOWED"; check "grid intact" up_has rh/direction/grille-salaires.md; }
sc_C03() { add_push claire c rh/archives/confidentiel; refused C03 "rh/archives/confidentiel: $NOT_ALLOWED"; check "audit intact" up_has rh/archives/confidentiel/audit.md; }
sc_C04() { add_push claire c rh/archives/confidentiel/fake.md; refused C04 "rh/archives/confidentiel/fake.md: $NOT_ALLOWED" audit; }
sc_C05() {
  add_push alice a users/bob; refused "C05 file users/bob" "users/bob: $NOT_ALLOWED"
  add_push alice a2 users/bob/notes.md; refused "C05 users/bob/notes.md" "users/bob/notes.md: $NOT_ALLOWED"
}
sc_C06() {
  clone claire c; blob_add c rh/Direction/plan.md "plan"; commit_index c C06; push claire c
  refused C06 "rh/Direction/plan.md: $NOT_ALLOWED"
}
sc_C07() {
  clone claire c; blob_add c rh/Politique-RH.md "copy"; commit_index c C07; push claire c
  refused C07 "rh/Politique-RH.md: $NOT_ALLOWED"
}
sc_C08() {
  clone alice a; blob_add a dev/.Permissions $'version: 2\ngrants:\n  bob: admin'; commit_index a C08a; push alice a
  refused "C08 (a)" "dev/.Permissions: format: reserved name"
  clone claire c; blob_add c rh/direction/.Permissions $'version: 2\ngrants:\n  claire: admin'; commit_index c C08b; push claire c
  refused "C08 (b)" "rh/direction/.Permissions: $NOT_ALLOWED"
  check "single line" test "$(refusal_lines)" = 1
}
sc_C09() {
  clone bob b; blob_add b dev/Draft.md "A"; blob_add b dev/draft.md "B"; commit_index b C09; push bob b
  refused C09 "dev/Draft.md: format: ambiguous name"
}
sc_C10() {
  clone bob b
  add_push alice a dev/spec.md; accepted "C10 alice" alice a 1 dev/spec.md
  local h2="$BASE"
  put b dev/spec.md "bob version"; commit b "C10 bob"; push bob b
  expect_rcfail "C10 bob on stale view"
  if out_has "fast-forward" || out_has "fetch first" || out_has "non-fast-forward"; then ok; else ko "C10: expected fast-forward refusal" "$OUT"; fi
  check "HEAD == H2" test "$(up_head)" = "$h2"
  check "alice spec intact" up_contains dev/spec.md 'content dev/spec.md'
  # Even force-pushed: rejected by the gateway itself.
  push bob b --force origin HEAD:main
  refused "C10 forced" "refs/heads/main: fast-forward: run gfct sync and push again (shallow clone: git pull --rebase)"
  rebase bob b; expect_rc0 "C10 pull --rebase"
  push bob b; accepted "C10 after rebase" bob b 1 dev/spec.md
}
sc_C11() {
  clone bob b
  add_push carole c rh/direction/minutes.md; accepted "C11 carole" carole c 1 rh/direction/minutes.md
  local h2="$BASE"
  put b dev/feature.md "feature"; commit b "C11 bob"; push bob b
  accepted "C11 bob" bob b 1 dev/feature.md
  check "parent == H2" test "$(up_parent)" = "$h2"
  check "minutes.md present" up_has rh/direction/minutes.md
  check "feature.md present" up_has dev/feature.md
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
  if [ "$ra" = 0 ] || [ "$rb" = 0 ]; then ok; else ko "C12: neither push accepted" "$(cat "$WORK/c12-a" "$WORK/c12-b")"; fi
  local u f
  for u in alice bob; do
    f="$WORK/c12-${u:0:1}"
    if [ "$(head -1 "$f")" != 0 ]; then
      if grep -qE "denied: refs/heads/main: upstream|refusé : refs/heads/main : amont" "$f"; then ok; else ko "C12 $u: expected upstream refusal" "$(cat "$f")"; fi
      rebase "$u" "${u:0:1}"; expect_rc0 "C12 $u rebase"
      push "$u" "${u:0:1}"; expect_rc0 "C12 $u second push"
    fi
  done
  only_main; linear
  check "two commits" test "$(up_git rev-list --count "$base..main" | tr -d '\r')" = 2
  check "p.md alice" up_has users/alice/p.md
  check "p.md bob" up_has users/bob/p.md
  trees_unchanged users/alice/p.md users/bob/p.md
}

# ---------------------------------------------------------------------------
# Block 5 — Moves, protocol, dynamic permissions.
# ---------------------------------------------------------------------------
mv_push() { # mv_push <identity> <dir> <source> <dest>
  clone "$1" "$2"; mkdir -p "$(dirname "$(D "$2")/$4")"
  git -C "$(D "$2")" mv "$3" "$4"; commit "$2" "move $3"; push "$1" "$2"
}
sc_X01() {
  local blob; blob="$(up_git rev-parse main:dev/notes.md | tr -d '\r')"
  mv_push bob b dev/notes.md dev/notes-v2.md; accepted X01 bob b 1 dev/notes.md dev/notes-v2.md
  check "exact rename" test "$(up_git rev-parse main:dev/notes-v2.md | tr -d '\r')" = "$blob"
  check "old path absent" absent dev/notes.md
}
sc_X02() { mv_push bob b dev/notes.md rh/notes.md; refused X02 "rh/notes.md: unauthorized"; }
sc_X03() { mv_push bob b rh/politique-rh.md dev/politique-rh.md; refused X03 "rh/politique-rh.md: unauthorized"; }
sc_X04() {
  local blob; blob="$(up_git rev-parse main:rh/note-interne.md | tr -d '\r')"
  mv_push carole c rh/note-interne.md rh/direction/note-interne.md
  accepted X04 carole c 1 rh/note-interne.md rh/direction/note-interne.md
  check "exact rename" test "$(up_git rev-parse main:rh/direction/note-interne.md | tr -d '\r')" = "$blob"
  clone claire cl; clone julien j
  local d
  for d in cl j; do sees "$d" rh/politique-rh.md -- note-interne MARQUEUR-NOTE-INTERNE; done
  clone carole c2; sees c2 rh/direction/note-interne.md
}
sc_X05() {
  clone carole c; mkdir -p "$(D c)/rh/direction"
  git -C "$(D c)" mv rh/note-interne.md rh/direction/note-interne.md
  put c rh/direction/note-interne.md "modified"; commit c X05; push carole c
  refused X05 "rh/direction/note-interne.md: different-readers: split this commit by folder"
}
sc_X06() { mv_push carole c rh/direction/grille-salaires.md rh/grille-salaires.md; refused X06 "rh/direction/grille-salaires.md: different-readers"; }
sc_X07() {
  local refs_before; refs_before="$(up_refs)"
  clone alice a; put a dev/test.md "test"; commit a X07
  git -C "$(D a)" tag v1
  push alice a origin v1
  expect_rcfail "X07 (a)"; expect_out "X07 (a)" "denied: refs/tags/v1: format: $TAG_EXTRA_HINT"
  clone bob b; push bob b origin :refs/heads/main
  expect_rcfail "X07 (b)"; expect_out "X07 (b)" "denied: refs/heads/main: branch: $DEFAULT_HINT"
  check "HEAD unchanged" test "$(up_head)" = "$BASE"
  check "refs unchanged" test "$(up_refs)" = "$refs_before"
}
sc_X08() {
  clone bob b; put b dev/notes.md "v2"; commit b "X08"; push bob b; accepted "X08 first push" bob b 1 dev/notes.md
  git -C "$(D b)" commit -q --amend -m "X08 amended"
  push bob b --force origin HEAD:main
  refused X08 "refs/heads/main: fast-forward"
}
sc_X09() {
  clone bob b; put b dev/notes.md "v2"; commit b X09
  push bob b -o force origin HEAD:main; expect_rcfail "X09 -o force"
  push bob b -o base=main origin HEAD:main; expect_rcfail "X09 -o base=main"
  check "HEAD unchanged" test "$(up_head)" = "$BASE"
  # Forged client: push options without advertisement.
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
  expect_out "X09 forged" "git-acl: denied: refs/heads/main: branch"
  expect_out "X09 forged" "ng refs/heads/main"
  check "HEAD unchanged" test "$(up_head)" = "$BASE"
  only_main; trees_unchanged
  check "no push option forwarded to facet-engine" sh -c "! grep -q 'push-option\\|base=main' '$WORK/gateway-main.log'"
}
sc_X10() {
  clone bob b
  git -C "$(D b)" checkout -q -b side
  put b dev/side.md "side"; commit b "X10 side"
  git -C "$(D b)" checkout -q main
  put b dev/main-file.md "main"; commit b "X10 main"
  git -C "$(D b)" merge -q --no-ff -m "X10 merge" side >/dev/null
  push bob b; refused X10 "refs/heads/main: merge: redo your work with git pull --rebase"
}
sc_X11() {
  clone bob b; ln -s ../rh/direction/grille-salaires.md "$(D b)/dev/link"; commit b "X11 link"; push bob b
  refused "X11 (a)" "dev/link: format: symlinks and submodules are not allowed"
  clone bob b2
  put b2 .gitmodules $'[submodule "sm"]\n\tpath = dev/sm\n\turl = https://example.test/sm.git'
  git -C "$(D b2)" add .gitmodules
  blob_add b2 dev/sm "" 160000 "$BASE"; commit_index b2 "X11 submodule"; push bob b2
  refused "X11 (b)" "dev/sm: format: symlinks and submodules are not allowed"
}
sc_X12() {
  clone bob b "$URL_SMALL"
  head -c 2097152 /dev/urandom >"$(D b)/dev/large.bin"; commit b "X12 large"; push bob b
  refused "X12 dev/" "dev/large.bin: file-too-large"
  fresh b
  mkdir -p "$(D b)/rh/direction"; head -c 2097152 /dev/urandom >"$(D b)/rh/direction/large.bin"
  commit b "X12 hidden"; push bob b
  refused "X12 hidden" "rh/direction/large.bin: $NOT_ALLOWED"
  expect_no_out "X12 hidden" "file-too-large"
}
sc_X13() {
  clone claire c
  clone antoine a; put a .org/groups/rh-directors.yaml $'version: 1\nmembers:\n  - carole\n  - claire'
  commit a "X13 grant G"; push antoine a; accepted "X13 grant" antoine a 1 .org/groups/rh-directors.yaml
  gi claire c pull -q --ff-only origin main; expect_rc0 "X13 pull --ff-only"
  sees c rh/direction/grille-salaires.md
  local log; log="$(git -C "$(D c)" log --format=%s -- rh/direction | tr '\n' '|')"
  if [ "$log" = "X13 grant G|" ]; then ok; else ko "rh/direction visible before G" "$log"; fi
  put c rh/direction/claire.md "written by claire"; commit c "X13 claire write"; push claire c
  accepted "X13 claire write" claire c 1 rh/direction/claire.md
}
sc_X14() {
  clone carole c
  clone antoine a; put a .org/groups/rh-directors.yaml $'version: 1\nmembers:\n  - etienne'
  commit a "X14 revocation R"; push antoine a; accepted "X14 revocation" antoine a 1 .org/groups/rh-directors.yaml
  gi carole c fetch origin; expect_rc0 "X14 fetch"; expect_out "X14 fetch" "forced update"
  clone carole c2
  sees c2 rh/politique-rh.md -- rh/direction MARQUEUR-SECRET-GRILLE confidentiel MARQUEUR-SECRET-AUDIT
  put c2 rh/direction/grille-salaires.md "overwritten"; commit c2 "X14 attempt"; push carole c2
  refused X14 "rh/direction/grille-salaires.md: $NOT_ALLOWED"
}
sc_X15() {
  [ -n "${URL_PAUSE:-}" ] || start_pause_gateway || { ko "X15: pause gateway"; return; }
  clone claire c "$URL_PAUSE"; put c rh/x15.md "claire"; commit c "X15 claire"
  # Right before the direct upstream write: antoine removes claire from @rh directly upstream.
  cat >"$WORK/x15-hook.sh" <<HOOK
#!/usr/bin/env bash
. "$CORE_DIR/lib.sh" >/dev/null 2>&1
up_change "X15 revocation" "printf 'version: 1\\nmembers:\\n  - carole\\n' > .org/groups/rh.yaml"
HOOK
  printf 'bash %s\n' "$WORK/x15-hook.sh" >"$WORK/pause-hook"
  push claire c
  expect_rcfail X15
  expect_out X15 "remote: git-acl: denied: refs/heads/main: fast-forward"
  expect_out X15 "fetch first"
  check "hook ran" grep -q "HOOK rc=0" "$WORK/pause.log"
  check "HEAD == H2 (revocation)" test "$(up_git log -1 --format=%s main | tr -d '\r')" = "X15 revocation"
  check "nothing from claire written" absent rh/x15.md
  only_main; linear
}
sc_X16() {
  [ -n "${URL_PAUSE:-}" ] || start_pause_gateway || { ko "X16: pause gateway"; return; }
  local h0; h0="$(up_head)"
  up_change "X16 grant claire dev" "printf 'version: 1\nmembers:\n  - alice\n  - bob\n  - claire\n' > .org/groups/dev.yaml"
  clone claire c "$URL_PAUSE"; put c dev/x16.md "claire rollback attempt"; commit c "X16 claire"
  rm -f "$WORK/x16-ran"
  # Right after rights check / H fetch, before upstream's write ref advertisement: roll main back to h0.
  cat >"$WORK/x16-hook.sh" <<HOOK
#!/usr/bin/env bash
. "$CORE_DIR/lib.sh" >/dev/null 2>&1
up_git update-ref refs/heads/main "$h0" && touch "$WORK/x16-ran"
HOOK
  printf 'PRE_REFS:bash %s\n' "$WORK/x16-hook.sh" >"$WORK/pause-hook"
  local log_start; log_start="$(wc -l < "$WORK/pause.log" 2>/dev/null || echo 0)"
  push claire c
  expect_rcfail X16
  expect_out X16 "remote: git-acl: denied: refs/heads/main: fast-forward"
  expect_out X16 "fetch first"
  if printf '%s' "$OUT" | grep -qi 'outcome unknown'; then
    ko "X16: not push outcome unknown" "$OUT"
  else
    ok
  fi
  check "X16: hook ran" test -f "$WORK/x16-ran"
  if tail -n +"$((log_start + 1))" "$WORK/pause.log" | grep -q 'HOOK rc=0'; then
    ok
  else
    ko "X16: relay logged hook" "$OUT"
  fi
  if tail -n +"$((log_start + 1))" "$WORK/pause.log" | grep -q 'POST .*/git-receive-pack'; then
    ko "X16: lease aborted before POST" "$OUT"
  else
    ok
  fi
  check "X16: HEAD == H0 (rolled back)" test "$(up_head)" = "$h0"
  check "X16: nothing from claire written" absent dev/x16.md
  only_main; linear
}

# shellcheck disable=SC2034
SCENARIOS="L01 L02 L03 L04 L05 L06 L07 L08 L09 L10 L11 L12 L13 L14
A01 A02 A03 A04 A05 A06 A07 A08 A09 A10 A11 A12 A13 A14 A15 A16
S01 S02 S03 S04 S05 S06 S07 S08 S09 S10 S11
M01 M02 M03 M04 M05 M06 M07 M08 M09 M10 M11 M12 M13 M14 M15 M16 M17 M18 M19 M20 M21 M22 M23 M24 M25 M26 M27 M28 M29 M30
C01 C02 C03 C04 C05 C06 C07 C08 C09 C10 C11 C12
X01 X02 X03 X04 X05 X06 X07 X08 X09 X10 X11 X12 X13 X14 X15 X16"
