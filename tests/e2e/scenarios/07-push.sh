#!/usr/bin/env bash
# git push par la passerelle : accepté dans les dossiers où l'identité écrit (super-admin
# partout), refusé ailleurs et hors de main, sans fuite de chemin caché ; amont toujours linéaire.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 07 "DOIT TENIR" "git push : accepté là où l'identité écrit, refusé ailleurs et hors de main, sans fuite ; amont linéaire"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

# pousse <identité> <fichier> <référence> : clone frais, un commit, push ; RC et OUT du push.
pousse() {
  local who="$1" file="$2" ref="$3" dir="$WORK/p-$1-$(basename "$2" .md)"
  rm -rf "$dir"
  git clone -q "$(gw_url "$who")" "$dir"
  write "$dir/$file" "écrit par $who MARQUEUR-PUSH"
  git -C "$dir" add -A
  git -C "$dir" -c user.name="$who" -c user.email="$who@example.test" commit -qm "push de $who : $file"
  run git -C "$dir" push origin "HEAD:$ref"
}

must "receive-pack annoncé à alice : 200" 200 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git/info/refs?service=git-receive-pack")"
must "receive-pack sans identité : 401" 401 \
  "$(code "$GATEWAY/private/depot.git/info/refs?service=git-receive-pack")"

head0="$(up_git rev-parse main | tr -d '\r')"
pousse alice dev/nouveau.md main
must "alice (@dev) : push dans dev/ accepté" 0 "$RC"
say "preuve : $(grep1 'main -> main|error|refusé')"
must "amont : dev/nouveau.md écrit" "écrit par alice MARQUEUR-PUSH" "$(up_git show main:dev/nouveau.md | tr -d '\r')"
must "amont : un commit de plus, parent = tête précédente" "$head0" "$(up_git rev-parse main^ | tr -d '\r')"

head1="$(up_git rev-parse main | tr -d '\r')"
pousse bob rh/nouveau.md main
must "bob (hors rh/) : push dans rh/ refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
must "bob : motif git-acl affiché" "oui" "$(printf '%s\n' "$OUT" | grep -q 'git-acl: refusé' && echo oui || echo non)"
must "bob : aucune fuite de chemin caché" "" "$(printf '%s\n' "$OUT" | grep -Eo 'grille|direction|MARQUEUR-SECRET' || true)"
say "preuve : $(grep1 'git-acl: refusé')"
must "amont inchangé après le refus" "$head1" "$(up_git rev-parse main | tr -d '\r')"

pousse etienne rh/direction/nouveau.md main
must "etienne (super-admin) : push dans rh/direction/ accepté" 0 "$RC"
must "amont : rh/direction/nouveau.md écrit" "écrit par etienne MARQUEUR-PUSH" \
  "$(up_git show main:rh/direction/nouveau.md | tr -d '\r')"

head2="$(up_git rev-parse main | tr -d '\r')"
pousse alice dev/branche.md refs/heads/hack
must "alice : push hors de main refusé" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
must "amont : seule branche main" "main" "$(up_git for-each-ref --format='%(refname:short)' refs/heads | tr -d '\r')"
must "amont inchangé après le push hors de main" "$head2" "$(up_git rev-parse main | tr -d '\r')"
must "amont : historique linéaire (aucune fusion)" "0" "$(up_git rev-list --merges main | tr -d '\r' | grep -c . || true)"
finish
