#!/usr/bin/env bash
# Dépôt réel etdej/git-acl-demo (a98ef33) servi par la passerelle Rust devant josh durci :
# vues des six utilisateurs, rejets d'authentification et pushs refusés sans mutation amont.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 13 "DOIT TENIR" "Dépôt réel etdej/git-acl-demo : vues des 6 rôles, rejets auth et pushs refusés sans mutation amont"
env_ensure
reset_demo

head0="$(up_git rev-parse main)"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

check_demo_user() {
  local who="$1" want="$2" hidden="$3" p
  local dir="$WORK/demo-$who"
  run git clone -q "$(gw_url "$who")" "$dir"
  must "$who : clone" 0 "$RC"
  for p in $want; do
    must "$who : voit $p" "présent" "$([ -e "$dir/$p" ] && echo présent || echo absent)"
  done
  for p in $hidden; do
    must "$who : ne voit pas $p" "absent" "$([ -e "$dir/$p" ] && echo présent || echo absent)"
    must "$who : $p absent de l'historique" "absent" \
      "$( (git -C "$dir" rev-list --all --objects | grep -Fq -- "$p" || git -C "$dir" log --all --stat --format='%B' | grep -Fq -- "$p") && echo présent || echo absent )"
  done
}

check_demo_user etienne \
  "README.md direction/strategie-2027.md rh/confidentiel/enquete-interne.md users/alice/notes.md users/bob/notes.md" \
  ""
must "etienne : même tête que l'amont ($head0)" "$head0" "$(git -C "$WORK/demo-etienne" rev-parse HEAD)"

check_demo_user alice \
  "README.md company-brain/SKILL.md dev/choix-tech.md dev/stack.md users/alice/notes.md rh/politique-rh.md direction/annonce-reorg.md" \
  "users/bob/notes.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md direction/strategie-2027.md"

check_demo_user bob \
  "dev/stack.md users/bob/notes.md rh/politique-rh.md" \
  "users/alice/notes.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md direction/strategie-2027.md direction/annonce-reorg.md"

check_demo_user claire \
  "rh/politique-rh.md" \
  "rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md users/bob/notes.md direction/strategie-2027.md"

check_demo_user carole \
  "rh/politique-rh.md rh/grille-salaires.md rh/confidentiel/enquete-interne.md" \
  "users/alice/notes.md users/bob/notes.md direction/strategie-2027.md"

check_demo_user julien \
  "direction/annonce-reorg.md dev/stack.md" \
  "direction/strategie-2027.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md users/bob/notes.md"

must "sans auth → 401" 401 "$(code "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "identifiant invalide ../bad → 401" 401 "$(code -u "$(basic_as ../bad)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "utilisateur inconnu mallory → 403" 403 "$(code -u "$(basic_as mallory)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"

deny_push() {
  local label="$1" relpath="$2" refspec="$3"
  local dir="$WORK/deny-$label"
  rm -rf "$dir"
  git clone -q "$(gw_url bob)" "$dir"
  mkdir -p "$(dirname "$dir/$relpath")"
  printf 'tentative %s\n' "$label" >"$dir/$relpath"
  git -C "$dir" -c user.name=bob -c user.email=bob@example.test add -A
  git -C "$dir" -c user.name=bob -c user.email=bob@example.test commit -qm "denied $label"
  run git -C "$dir" push origin "$refspec"
  must "bob push ($label) : refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
  must "bob push ($label) : aucune fuite de chemin caché" "" \
    "$(printf '%s\n' "$OUT" | grep -Eo 'enquete-interne|strategie-2027|grille-salaires' || true)"
}

deny_push read-only rh/politique-rh.md HEAD:main
deny_push hors-vue users/alice/notes.md HEAD:main
deny_push collision rh/confidentiel HEAD:main
deny_push autre-branche users/bob/notes.md HEAD:refs/heads/hack

must "amont inchangé après tous les essais" "$head0" "$(up_git rev-parse main)"
must "amont : seule branche main" "main" "$(up_git for-each-ref --format='%(refname:short)' refs/heads | tr -d '\r')"
finish
