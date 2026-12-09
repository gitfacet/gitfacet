#!/usr/bin/env bash
# Vue liée à un commit amont précis (forme d'URL @<identifiant>), garde au push, et
# comportement quand l'amont avance entre la lecture et l'écriture.
. "$(dirname "$0")/../lib/common.sh"
scenario 18 "DOIT TENIR + OBS" "Vue épinglée par …git@<commit amont><filtre>.git ; un push épinglé échoue si l'amont a bougé ; -o force réécrit l'amont"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

F=':exclude[::rh/private/]'
pin_url() { echo "$JOSH/git/$1.git@$2$(enc_filter "$F").git"; }   # pin_url <dépôt> <commit amont complet>
advance() { # advance <dépôt> <tick> <fichier> <contenu> <message> : commit poussé directement dans l'amont
  reset_tick "$2"; write "$SEED_DIR/$3" "$4"
  det_commit "$SEED_DIR" "$5" "Etienne Durand"
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
}
say "vue : $F ; URL épinglée : …/<dépôt>.git@<commit amont sur 40 caractères><filtre>.git"

# --- (a) Vue épinglée sur H1 alors que l'amont est à H2.
setup_standard_upstream s18a
H1="$C8"
git clone -q "$(view_url s18a "$F")" "$WORK/ref"; V1="$(git -C "$WORK/ref" rev-parse HEAD)"
H2="$(advance s18a 20 dev/choix-tech.md "ADR v3 MARQUEUR-H2" "dev: v3 (H2)")"
run git clone -q "$(pin_url s18a "$H1")" "$WORK/pin"
must "(a) clone de la vue épinglée sur H1, amont à H2" 0 "$RC"
must "(a) tête servie = vue de H1 (même identifiant qu'un clone fait quand l'amont était à H1)" "$V1" \
  "$(git -C "$WORK/pin" rev-parse HEAD 2>&1)"
must "(a) rien de H2 dans la vue épinglée" "" "$(list_markers "$WORK/pin" 'MARQUEUR-H2')"
obs "(a) références annoncées par la vue épinglée" "HEAD refs/heads/_$H1" \
  "$(git ls-remote "$(pin_url s18a "$H1")" | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//')"
run git ls-remote "$(pin_url s18a "${H1:0:12}")"
obs "(a) identifiant abrégé" "refusé (HTTP 400, Invalid head ref)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Invalid head ref' && echo "refusé (HTTP 400, Invalid head ref)" || echo "code $RC")"
run git ls-remote "$(pin_url s18a 0123456789012345678901234567890123456789)"
obs "(a) identifiant inconnu de l'amont" "refusé (HTTP 500, not our ref)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'not our ref' && echo "refusé (HTTP 500, not our ref)" || echo "code $RC")"

# --- (b) Push par l'URL épinglée : garde « l'amont est toujours à H ».
setup_standard_upstream s18b
git clone -q "$(pin_url s18b "$C8")" "$WORK/b1"
write "$WORK/b1/rh/politique-rh.md" "Politique v2 par Carole"
reset_tick 100; client_commit "$WORK/b1" "carole: politique v2" "Carole Petit" >/dev/null
run git -C "$WORK/b1" push origin HEAD:refs/heads/main
must "(b) push épinglé sur H, amont toujours à H : accepté, posé sur H" "0 $C8" "$RC $(up_git git s18b rev-parse main~1)"
H2="$(up_git git s18b rev-parse main)"

git clone -q "$(pin_url s18b "$H2")" "$WORK/b2"
git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s18b.git" main
H3="$(advance s18b 30 dev/choix-tech.md "ADR v3 visible" "dev: v3 visible (H3)")"
write "$WORK/b2/rh/politique-rh.md" "Politique v3 par Carole"
reset_tick 101; client_commit "$WORK/b2" "carole: politique v3" "Carole Petit" >/dev/null
run git -C "$WORK/b2" push origin HEAD:refs/heads/main
must "(b) push épinglé sur H2, amont avancé à H3 (commit visible) : refusé, amont inchangé" "refus $H3" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté) $(up_git git s18b rev-parse main)"
say "preuve : $(grep1 'non-fast-forward')"

git clone -q "$(pin_url s18b "$H3")" "$WORK/b3"
H4="$(advance s18b 40 rh/private/notes.md "Notes v2 MARQUEUR-H4-CACHE" "rh: notes privées v2 (H4, caché)")"
write "$WORK/b3/rh/politique-rh.md" "Politique v4 par Carole"
reset_tick 102; client_commit "$WORK/b3" "carole: politique v4" "Carole Petit" >/dev/null
run git -C "$WORK/b3" push origin HEAD:refs/heads/main
must "(b) push épinglé sur H3, amont avancé à H4 (commit caché) : refusé, amont inchangé" "refus $H4" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté) $(up_git git s18b rev-parse main)"

# --- (c) Sans épinglage (vue ordinaire), aujourd'hui.
setup_standard_upstream s18c
git clone -q "$(view_url s18c "$F")" "$WORK/c"
H2="$(advance s18c 20 rh/private/notes.md "Notes v2 MARQUEUR-H2-CACHE" "rh: notes privées v2 (H2, caché)")"
write "$WORK/c/rh/politique-rh.md" "Politique v2 par Carole"
reset_tick 100; client_commit "$WORK/c" "carole: politique v2" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
obs "(c) amont avancé d'un commit caché : push d'une vue ordinaire" "accepté, posé sur le commit caché" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s18c rev-parse main~1)" = "$H2" ] && echo "accepté, posé sur le commit caché" || echo "code $RC")"
must "(c) le commit caché reste dans l'amont" "Notes v2 MARQUEUR-H2-CACHE" "$(up_git git s18c show main:rh/private/notes.md)"

git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s18c.git" main
H3="$(advance s18c 30 dev/choix-tech.md "ADR v3 amont" "dev: v3 amont (H3, visible)")"
write "$WORK/c/rh/politique-rh.md" "Politique v3 par Carole"
reset_tick 101; client_commit "$WORK/c" "carole: politique v3" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
obs "(c) amont avancé d'un commit visible (autre fichier)" "refusé par git côté client (fetch first)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'fetch first' && echo "refusé par git côté client (fetch first)" || echo "code $RC")"
git -C "$WORK/c" reset -q --hard HEAD~1
git -C "$WORK/c" pull -q --ff-only origin main
H4="$(advance s18c 40 dev/choix-tech.md "ADR v4 amont" "dev: v4 amont (H4, même fichier)")"
write "$WORK/c/dev/choix-tech.md" "ADR v4 par Carole"
reset_tick 102; client_commit "$WORK/c" "carole: ADR v4" "Carole Petit" >/dev/null
run git -C "$WORK/c" push origin HEAD:main
r1="$RC"
run git -C "$WORK/c" pull --no-rebase origin main
obs "(c) amont avancé d'un commit qui modifie le même fichier" "push refusé (fetch first), puis conflit au pull côté client" \
  "$([ "$r1" != 0 ] && echo "push refusé (fetch first)" || echo "push accepté"), $(printf '%s' "$OUT" | grep -q 'CONFLICT' && echo "puis conflit au pull côté client" || echo "pull sans conflit")"
must "(c) l'amont garde la version H4 du fichier" "ADR v4 amont" "$(up_git git s18c show main:dev/choix-tech.md)"
git -C "$WORK/c" merge --abort 2>/dev/null

# --- (d) Options de push : -o force réécrit l'historique de l'amont.
setup_standard_upstream s18d
git clone -q "$(pin_url s18d "$C8")" "$WORK/d"
H2="$(advance s18d 20 rh/private/notes.md "Notes v2 MARQUEUR-H2-CACHE" "rh: notes privées v2 (H2, caché)")"
write "$WORK/d/dev/choix-tech.md" "ADR forcée"
reset_tick 100; client_commit "$WORK/d" "mallory: forcé" "Mallory" >/dev/null
run git -C "$WORK/d" push origin HEAD:refs/heads/main
must "(d) sans option : push épinglé refusé (amont avancé)" "refus" "$([ "$RC" != 0 ] && echo refus || echo accepté)"
run git -C "$WORK/d" push -o force origin HEAD:refs/heads/main
obs "(d) FAILLE : même push avec -o force" "accepté en mode forcé : H2 (caché) effacé de l'historique de main" \
  "$([ "$RC" = 0 ] && printf '%s' "$OUT" | grep -q 'forced update' && echo "accepté en mode forcé" || echo "refusé (code $RC)") : $(
     up_git git s18d merge-base --is-ancestor "$H2" main && echo "H2 conservé" || echo "H2 (caché) effacé de l'historique de main")"
say "preuve : $(grep1 'forced update')"

setup_standard_upstream s18e
git clone -q "$(view_url s18e "$F")" "$WORK/e"
orphan="$(git -C "$WORK/e" commit-tree -m "mallory: orphelin" "HEAD^{tree}")"
run git -C "$WORK/e" push -f origin "$orphan:refs/heads/main"
obs "(e) commit sans parent, git push -f seul" "refusé" "$([ "$RC" != 0 ] && echo refusé || echo accepté)"
run git -C "$WORK/e" push -f -o force origin "$orphan:refs/heads/main"
obs "(e) FAILLE : commit sans parent avec -o force : contenu caché rh/private/ effacé de l'amont" \
  "accepté : historique remplacé, rh/private/notes.md supprimé" \
  "$([ "$RC" = 0 ] && echo accepté || echo "refusé (code $RC)") : $(
     [ "$(up_git git s18e rev-list --count main)" = 1 ] && echo -n "historique remplacé, " || echo -n "historique conservé, "
     up_git git s18e cat-file -e main:rh/private/notes.md 2>/dev/null && echo "rh/private/notes.md présent" || echo "rh/private/notes.md supprimé")"
# Options lues par josh (code de josh-proxy, PushOptions) : merge, allow_orphans, edit,
# create, force, base, author. Aucune ne compare la tête amont à une valeur attendue.
obs "(e) josh annonce les options de push à tout client (receive.advertisePushOptions)" "true" \
  "$("${COMPOSE[@]}" exec -T -u git josh git -C /data/git/overlay config receive.advertisePushOptions 2>&1)"
finish
