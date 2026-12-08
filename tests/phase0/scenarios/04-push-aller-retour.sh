#!/usr/bin/env bash
# Aller-retour push : un commit fait dans une vue arrive dans l'amont au bon endroit.
. "$(dirname "$0")/../lib/common.sh"
scenario 04 "DOIT TENIR + OBS" "Un push depuis une vue arrive dans l'amont au bon chemin, sans toucher le reste, sans divergence"
env_ensure
setup_standard_upstream s04

F=':[::company-brain/,::dev/]'
V="$(view_url s04 "$F")"
say "filtre : $F"
C="$WORK/bob"
run git clone -q "$V" "$C"; must "clone" 0 "$RC"

write "$C/dev/nouveau.md" "Nouvelle note de Bob"
write "$C/company-brain/SKILL.md" "Skill Company Brain v3 par Bob"
reset_tick 100
local_head="$(client_commit "$C" "bob: note et skill v3" "Bob Leroy")"
run git -C "$C" push origin HEAD:main
must "le push est accepté" 0 "$RC"
say "$(grep1 'JOSH_PUSH')"

up_head="$(up_git git s04 rev-parse main)"
must "l'amont avance d'un commit posé sur C8 (avance rapide)" "$C8" "$(up_git git s04 rev-parse main~1)"
must "fichiers modifiés dans l'amont" "company-brain/SKILL.md dev/nouveau.md" \
  "$(up_git git s04 diff --name-only "$C8" main | tr '\n' ' ' | sed 's/ $//')"
must "arbre rh/ de l'amont inchangé" "$(up_git git s04 rev-parse "$C8:rh")" "$(up_git git s04 rev-parse main:rh)"
must "arbre .org/ et .permissions racine inchangés" \
  "$(up_git git s04 rev-parse "$C8:.org") $(up_git git s04 rev-parse "$C8:.permissions")" \
  "$(up_git git s04 rev-parse main:.org) $(up_git git s04 rev-parse main:.permissions)"
must "message, auteur et date du client conservés dans l'amont" \
  "bob: note et skill v3 / Bob Leroy / $(git -C "$C" log -1 --format=%aI)" \
  "$(up_git git s04 log -1 --format='%s / %an / %aI' main)"

git -C "$C" fetch -q origin
must "après push puis fetch : la référence distante = le commit local (aucune réécriture)" "$local_head" \
  "$(git -C "$C" rev-parse origin/main)"
run git clone -q "$V" "$WORK/neuf"
must "un clone neuf de la vue donne le même identifiant" "$local_head" "$(git -C "$WORK/neuf" rev-parse HEAD)"

# Push alors que l'amont a avancé sur un chemin invisible pour Bob.
reset_tick 200
git -C "$SEED_DIR" pull -q --ff-only "$UPSTREAM/git/s04.git" main
write "$SEED_DIR/rh/politique-rh.md" "Politique RH v2 MARQUEUR-POLITIQUE-V2"
hidden_c="$(det_commit "$SEED_DIR" "rh: politique v2 (invisible pour Bob)" "Carole Petit")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s04.git" main
git -C "$C" fetch -q origin
obs "un commit amont sur un chemin caché ne change pas la vue de Bob" "inchangée" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$local_head" ] && echo inchangée || echo modifiée)"
write "$C/dev/nouveau.md" "Deuxième version"
reset_tick 300
local2="$(client_commit "$C" "bob: deuxième push" "Bob Leroy")"
run git -C "$C" push origin HEAD:main
obs "push de Bob par-dessus un commit amont invisible" "accepté" "$([ "$RC" = 0 ] && echo accepté || echo "refusé: $(grep1 'rejected|error')")"
must "le commit amont invisible est conservé (parent du commit de Bob)" "$hidden_c" "$(up_git git s04 rev-parse main~1)"
git -C "$C" fetch -q origin
obs "après ce push : référence distante = commit local" "identiques" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$local2" ] && echo identiques || echo "différentes (REWRITE)")"
finish
