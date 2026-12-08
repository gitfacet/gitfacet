#!/usr/bin/env bash
# Branches et étiquettes : ce que josh annonce et sert à travers une vue, en plus de main.
. "$(dirname "$0")/../lib/common.sh"
scenario 16 "DOIT TENIR + OBS" "Toutes les branches et étiquettes passent à travers une vue ; @refs/heads/main limite la lecture, pas l'écriture"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)
setup_standard_upstream s16

# Amont : main = C8 ; branche brouillon partie de C5, avec un fichier dans le dossier
# caché rh/direction/ et un fichier dans rh/ (dossier visible) ; étiquettes v1 (simple,
# sur C3) et v2 (annotée, sur C6).
git -C "$SEED_DIR" checkout -q -b brouillon "$C5"
reset_tick 30
write "$SEED_DIR/rh/direction/plan.md" "Plan brouillon MARQUEUR-BROUILLON-CACHE"
write "$SEED_DIR/rh/ancien.md" "Ancien texte MARQUEUR-BROUILLON-AVANT-OCTROI"
det_commit "$SEED_DIR" "brouillon MSG-BROUILLON" "Diane Roux" >/dev/null
git -C "$SEED_DIR" checkout -q main
git -C "$SEED_DIR" tag v1 "$C3"
git -C "$SEED_DIR" tag -a -m "version 2 MSG-ETIQUETTE-ANNOTEE" v2 "$C6"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s16.git" main brouillon v1 v2

refs() { git ls-remote "$1" 2>&1 | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//'; }
files() { git -C "$1" ls-tree -r --name-only "$2" 2>&1 | tr '\n' ' ' | sed 's/ $//'; }

# --- (a) Références annoncées par une vue.
F=':exclude[::rh/direction/]'
V="$(view_url s16 "$F")"
say "(a) vue : $F"
obs "(a) références annoncées par la vue" "HEAD refs/heads/brouillon refs/heads/main refs/tags/v1 refs/tags/v2" "$(refs "$V")"
obs "(a) étiquette annotée : josh l'annonce comme une étiquette simple (message perdu)" \
  "pas de v2^{}, message absent" \
  "$(git ls-remote "$V" | grep -q 'v2\^{}' && echo "v2^{} présent" || echo "pas de v2^{}"), $(
     git clone -q "$V" "$WORK/a" && n=$(list_markers "$WORK/a" 'MSG-ETIQUETTE-ANNOTEE'); [ -n "$n" ] && echo "message présent" || echo "message absent")"
obs "(a) vue ::dev/ : une étiquette dont la vue serait vide disparaît (v1 sur C3)" \
  "HEAD refs/heads/brouillon refs/heads/main refs/tags/v2" "$(refs "$(view_url s16 '::dev/')")"

# --- (b) L'autre branche se clone à travers la vue, filtrée.
run git clone -q -b brouillon "$V" "$WORK/b"
must "(b) clone de la branche brouillon à travers la vue" 0 "$RC"
must "(b) le filtre s'applique à brouillon : rh/direction/ absent (contenu, nom)" " " \
  "$(list_markers "$WORK/b" 'MARQUEUR-BROUILLON-CACHE') $(all_tree_paths "$WORK/b" | grep -xE 'direction|plan.md' | tr '\n' ' ')"
obs "(b) fichiers de brouillon dans la vue" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/.permissions rh/ancien.md rh/grille-salaires.md rh/politique-rh.md" \
  "$(files "$WORK/b" HEAD)"

# --- (c) Coupure dans le temps : une branche qui n'est pas ancêtre de G échappe à « <G ».
reset_tick 40
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
G="$(det_commit "$SEED_DIR" "partage: rh/ pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s16.git" main
FT=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "(c) G = $G (brouillon a été créé avant G) ; filtre : $FT"
run git clone -q "$(view_url s16 "$FT")" "$WORK/c"
must "(c) branche main seule : aucun contenu rh/ antérieur à G" "" \
  "$(git -C "$WORK/c" rev-list main | while read -r c; do git -C "$WORK/c" ls-tree -r "$c"; done | awk '{print $3}' | sort -u |
     while read -r b; do git -C "$WORK/c" cat-file -p "$b"; done | LC_ALL=C grep -aoE 'MARQUEUR-SECRET-GRILLE-V1' | sort -u)"
obs "(c) FUITE par la branche brouillon : contenu rh/ antérieur à G servi en entier" \
  "fuite : MARQUEUR-BROUILLON-AVANT-OCTROI MARQUEUR-BROUILLON-CACHE MARQUEUR-SECRET-GRILLE-V1 MSG-BROUILLON" \
  "$(n=$(list_markers "$WORK/c" 'MARQUEUR-BROUILLON-[A-Z-]+|MARQUEUR-SECRET-GRILLE-V1|MSG-BROUILLON'); [ -n "$n" ] && echo "fuite : ${n% }" || echo "pas de fuite")"
say "preuve : origin/brouillon dans la vue coupée = $(files "$WORK/c" origin/brouillon)"

# --- (d) Limiter la vue à une branche : forme d'URL <dépôt>.git@refs/heads/main<filtre>.git
VM="$JOSH/git/s16.git@refs/heads/main$(enc_filter "$FT").git"
say "(d) URL : …/s16.git@refs/heads/main<filtre>.git"
must "(d) @refs/heads/main : seules HEAD et main sont annoncées" "HEAD refs/heads/main" "$(refs "$VM")"
run git clone -q "$VM" "$WORK/d"
must "(d) @refs/heads/main avec coupure : aucune fuite antérieure à G" "" \
  "$(list_markers "$WORK/d" 'MARQUEUR-BROUILLON-[A-Z-]+|MARQUEUR-SECRET-GRILLE-V1|MSG-BROUILLON')"
BV="$(git ls-remote "$(view_url s16 "$FT")" refs/heads/brouillon | cut -f1)"
run git -C "$WORK/d" fetch origin "$BV"
must "(d) @refs/heads/main : brouillon demandé par son identifiant de vue refusé (josh durci)" "refus" \
  "$([ "$RC" != 0 ] && echo refus || echo obtenu)"
say "preuve : $(grep1 'unadvertised|not our ref')"
obs "(d) aucune option de josh-proxy ne limite les branches servies" \
  "options : --remote --local --poll --gc --require-auth --no-background --port --cache-duration --filter-prefix --http-retry" \
  "options : $("${COMPOSE[@]}" exec -T josh josh-proxy --help 2>/dev/null | grep -oE '^ +(-[a-z], )?--[a-z-]+' | grep -oE -- '--[a-z-]+' | grep -vE -- '--(help|version)' | tr '\n' ' ' | sed 's/ $//')"

# --- (e) Écrire dans une autre branche que main.
before_main="$(up_git git s16 rev-parse main)"
write "$WORK/b/rh/ancien.md" "Modifié par Bob sur brouillon"
reset_tick 100; client_commit "$WORK/b" "bob: brouillon" "Bob Leroy" >/dev/null
run git -C "$WORK/b" push origin HEAD:brouillon
obs "(e) push vers brouillon à travers la vue" "accepté, posé sur brouillon de l'amont" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s16 log -1 --format=%s brouillon)" = "bob: brouillon" ] && echo "accepté, posé sur brouillon de l'amont" || echo "refusé (code $RC)")"
must "(e) push vers brouillon : main et le dossier caché de brouillon intacts dans l'amont" \
  "$before_main Plan brouillon MARQUEUR-BROUILLON-CACHE" \
  "$(up_git git s16 rev-parse main) $(up_git git s16 show brouillon:rh/direction/plan.md 2>&1)"

write "$WORK/b/rh/ancien.md" "Modifié par Bob via l'URL limitée à main"
reset_tick 101; client_commit "$WORK/b" "bob: via @main" "Bob Leroy" >/dev/null
run git -C "$WORK/b" push "$JOSH/git/s16.git@refs/heads/main$(enc_filter "$F").git" HEAD:refs/heads/brouillon
obs "(e) push vers brouillon par l'URL @refs/heads/main" "accepté (l'URL ne limite pas l'écriture)" \
  "$([ "$RC" = 0 ] && [ "$(up_git git s16 log -1 --format=%s brouillon)" = "bob: via @main" ] && echo "accepté (l'URL ne limite pas l'écriture)" || echo "refusé (code $RC)")"

run git -C "$WORK/b" push origin HEAD:refs/heads/nouvelle
obs "(e) création d'une branche sans option" "refusée : Reference does not exist on remote" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'does not exist on remote' && echo "refusée : Reference does not exist on remote" || echo "code $RC")"
run git -C "$WORK/b" push -o base=main origin HEAD:refs/heads/nouvelle
obs "(e) création d'une branche avec -o base=main" "créée dans l'amont" \
  "$([ "$RC" = 0 ] && up_git git s16 rev-parse -q --verify refs/heads/nouvelle >/dev/null && echo "créée dans l'amont" || echo "refusée (code $RC)")"
git -C "$WORK/b" tag t-bob
run git -C "$WORK/b" push origin t-bob
obs "(e) push d'une étiquette" "refusé (hook declined)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'hook declined' && echo "refusé (hook declined)" || echo "code $RC")"
finish
