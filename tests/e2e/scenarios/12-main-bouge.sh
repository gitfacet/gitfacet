#!/usr/bin/env bash
# main avance au milieu d'une opération : entre l'annonce des références (GET info/refs) et la
# demande d'objets (POST git-upload-pack) d'un même clone ou fetch. Un relais local
# (lib/pause-proxy.py) retient la demande d'objets le temps d'écrire un commit dans l'amont.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 12 "DOIT TENIR" "main avance entre l'annonce et la demande d'objets : l'opération réussit avec la vue annoncée, jamais au-delà des droits de son commit"
env_ensure
reset_depot
SIG="$WORK/sig"; mkdir -p "$SIG"
# Commande du relais : signale qu'il attend, puis attend le feu vert.
HOOK="touch '$SIG/go'; i=0; while [ ! -e '$SIG/done' ] && [ \$i -lt 600 ]; do sleep 0.1; i=\$((i+1)); done"

# relais : démarre un relais neuf (son crochet ne joue qu'une fois), avant au_milieu.
relais() { rm -f "$SIG/go" "$SIG/done"; pause_proxy_start "$HOOK"; }
# au_milieu <commande git…> : lance l'opération à travers le relais ; dès que la demande
# d'objets arrive, écrit dans l'amont le commit préparé dans $SEED_DIR (puis la laisse
# partir). Définit RC, OUT et MOVED (tête de l'amont après l'écriture).
au_milieu() {
  local out="$WORK/au-milieu.out"
  ( "$@" >"$out" 2>&1; echo $? >"$out.rc" ) &
  local pid=$! i
  for i in $(seq 1 300); do [ -e "$SIG/go" ] && break; sleep 0.1; done
  if [ -e "$SIG/go" ]; then up_push "$SEED_DIR"; MOVED="$(up_git rev-parse main)"; else MOVED=""; fi
  touch "$SIG/done"
  wait "$pid"; RC="$(cat "$out.rc")"; OUT="$(cat "$out")"
  pause_proxy_stop
}

# --- (a) clone de claire ; pendant ce clone, un commit S ferme rh/ et y ajoute un secret.
H0="$(up_git rev-parse main)"
run git clone -q "$(gw_url claire)" "$WORK/ref0"     # vue de claire à H0, pour comparer
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-RH-PERMS'
write "$SEED_DIR/rh/licenciements.md" "Plan confidentiel MARQUEUR-SECRET-S"
reset_tick 20; S="$(det_commit "$SEED_DIR" "rh: restreint + plan MSG-CACHE-S" "Carole Petit")"
for v in 2 0; do
  # Pour la seconde variante, l'amont revient à H0 ; le relais réécrira S.
  [ "$v" = 0 ] && up_git update-ref refs/heads/main "$H0"
  must "v$v : avant l'opération, main est à H0" "$H0" "$(up_git rev-parse main)"
  d="$WORK/a-v$v"
  relais
  au_milieu git -c protocol.version=$v clone -q "$(pause_url claire)" "$d"
  must "v$v : main a bien avancé à S pendant le clone (entre annonce et demande d'objets)" "$S" "$MOVED"
  must "v$v : clone réussi" 0 "$RC"
  [ "$RC" != 0 ] && say "sortie : $(printf '%s' "$OUT" | tail -3 | tr '\n' ' ')"
  must "v$v : rien de S reçu (contenu, nom, message)" "" "$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|licenciements')"
  must "v$v : vue reçue = vue de claire à H0, celle qui a été annoncée" "$(git -C "$WORK/ref0" rev-parse HEAD)" \
    "$(git -C "$d" rev-parse HEAD 2>&1)"
  say "relais : $(tr '\n' ' ' <"$PAUSE_LOG" | sed -E 's/[0-9a-f]{40}/<id>/g' | cut -c1-260)"
  git -C "$d" remote set-url origin "$(gw_url claire)"
  run git -C "$d" fetch origin
  must "v$v : fetch suivant : vue de S (rh/ retiré, mise à jour forcée), toujours rien de S" "rh absent|" \
    "$(git -C "$d" ls-tree --name-only origin/main | grep -qx rh && echo "rh présent" || echo "rh absent")|$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|licenciements')"
done
must "journal : demandes d'objets de claire servies au commit annoncé H0 avec le filtre de H0 (clone de référence, v2, v0)" "3" \
  "$(gw_logs | grep 'user=claire ' | grep 'rest=git-upload-pack' | grep "head=$H0" | grep 'commit=annonce' | grep -c 'filter=:/:exclude\[::rh/direction/\]' || true)"

# --- (b) fetch de bob (dev/ seulement) ; pendant ce fetch, un commit modifie dev/ : le fetch
# reçoit l'état annoncé, le suivant reçoit le nouveau.
run git clone -q "$(gw_url bob)" "$WORK/b"
write "$SEED_DIR/dev/choix-tech.md" "ADR v2 MARQUEUR-DEV-V2"
advance 30 "dev: v2" "Bob Leroy" >/dev/null
write "$SEED_DIR/dev/choix-tech.md" "ADR v3 MARQUEUR-DEV-V3"
reset_tick 31; det_commit "$SEED_DIR" "dev: v3" "Bob Leroy" >/dev/null
relais
git -C "$WORK/b" remote set-url origin "$(pause_url bob)"
au_milieu git -C "$WORK/b" fetch origin
must "(b) fetch de bob pendant que main avance : réussi, reçoit l'état annoncé (v2)" "0 ADR v2 MARQUEUR-DEV-V2" \
  "$RC $(git -C "$WORK/b" show origin/main:dev/choix-tech.md 2>&1)"
git -C "$WORK/b" remote set-url origin "$(gw_url bob)"
run git -C "$WORK/b" fetch origin
must "(b) fetch suivant : v3" "0 ADR v3 MARQUEUR-DEV-V3" "$RC $(git -C "$WORK/b" show origin/main:dev/choix-tech.md 2>&1)"
finish
