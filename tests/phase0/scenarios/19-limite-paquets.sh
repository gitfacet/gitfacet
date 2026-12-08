#!/usr/bin/env bash
# Limite des 32 paquets dans le dépôt interne de josh (/data/git/overlay) : reproduction
# déterministe, puis remèdes applicables depuis le même conteneur.
. "$(dirname "$0")/../lib/common.sh"
scenario 19 "DOIT TENIR + OBS" "Au-delà de 32 paquets tout push échoue (mais arrive dans l'amont) ; « git repack -d --cruft » à chaud ou un redémarrage du conteneur répare"
env_ensure

jx() { "${COMPOSE[@]}" exec -T -u git josh "$@"; }
packs() { jx sh -c 'ls /data/git/overlay/objects/pack/ | grep -c "\.pack$"'; }
# Le regroupement que josh fait lui-même avec --gc (housekeeping.rs), plus deux réglages.
# - --cruft : les objets du dépôt interne ne sont référencés par aucune branche ; ils sont
#   gardés dans un paquet à part au lieu d'être supprimés.
# - GIT_ALTERNATE_OBJECT_DIRECTORIES + -l : josh déclare le miroir comme réserve d'objets
#   seulement en mémoire. Sans cela, un regroupement lancé pendant une requête échoue de
#   temps en temps (« fatal: bad tree object », sans dégât) sur ses références temporaires.
#   Mesuré : 1 échec sur 89 sans, 0 sur 87 avec, pendant 40 clones.
REPACK=(env GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects
  git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index -q)

josh_restart_clean
setup_standard_upstream s19
FA='::dev/'; FB=':exclude[::rh/private/]'
heads() { echo "$(git ls-remote "$(view_url s19 "$FA")" refs/heads/main | cut -f1) $(git ls-remote "$(view_url s19 "$FB")" refs/heads/main | cut -f1)"; }
obs "paquets dans le dépôt interne après redémarrage à vide" "0" "$(packs)"
git clone -q "$(view_url s19 "$FA")" "$WORK/c"
N=0
push_once() { N=$((N + 1)); write "$WORK/c/dev/compteur.md" "push $N"
  reset_tick $((200 + N)); client_commit "$WORK/c" "bob: push $N" "Bob Leroy" >/dev/null
  run git -C "$WORK/c" push origin HEAD:main; }
fill() { # pousse jusqu'à l'échec (40 au plus) ; FILL = « <pushs réussis> <paquets à l'échec> »
  local k=0
  while [ $k -lt 40 ]; do push_once; [ "$RC" != 0 ] && break; k=$((k + 1)); done
  FILL="$k $(packs)"; FILL_RC="$RC"; FILL_OUT="$OUT"
  FILL_LANDED="$(up_git git s19 log -1 --format=%s main)"
  # Le client se réaligne sur la vue (le push « refusé » peut y être déjà).
  git -C "$WORK/c" fetch -q origin && git -C "$WORK/c" reset -q --hard origin/main
}

# --- (a) Reproduction.
fill
obs "(a) pushs réussis avant l'échec, paquets au moment de l'échec (1 clone puis 2 paquets par push)" "16 34" "$FILL"
must "(a) au-delà de 32 paquets le push échoue (slotmap 32)" "échec slotmap" \
  "$([ "$FILL_RC" != 0 ] && printf '%s' "$FILL_OUT" | grep -q 'slotmap turned out to be too small with 32 entries' && echo "échec slotmap" || echo "code $FILL_RC")"
say "preuve : $(printf '%s\n' "$FILL_OUT" | grep -m1 slotmap | sed 's/^[[:space:]]*//')"
obs "(a) le push déclaré en échec au client est pourtant arrivé dans l'amont" "oui : bob: push 17" \
  "$([ "$FILL_LANDED" = "bob: push $N" ] && echo "oui : $FILL_LANDED" || echo "non (amont : $FILL_LANDED)")"
run git clone -q "$(view_url s19 "$FB")" "$WORK/x1"
obs "(a) les clones continuent de marcher" "clone réussi" "$([ "$RC" = 0 ] && echo "clone réussi" || echo "clone en échec")"

# --- (b) Remède 1 : regroupement à chaud, pendant que des clones tournent.
h="$(heads)"
( ko=0; for k in $(seq 1 12); do
    git clone -q "$(view_url s19 ":[::dev/,::rh/,::company-brain/]:exclude[::rh/private/]")" "$WORK/bg$k" 2>/dev/null || ko=$((ko + 1))
    rm -rf "$WORK/bg$k"; done; echo "$ko" >"$WORK/bg-ko" ) &
bg=$!
rk=0; for k in 1 2 3 4 5; do jx "${REPACK[@]}" || rk=$((rk + 1)); done
wait "$bg"
say "(b) commande : docker exec -u git <conteneur josh> ${REPACK[*]}"
must "(b) regroupement à chaud : 5 passes sans erreur, 12 clones simultanés sans erreur" "0 0" "$rk $(cat "$WORK/bg-ko")"
obs "(b) paquets après regroupement" "1" "$(packs)"
must "(b) mêmes identifiants de vue avant et après regroupement" "$h" "$(heads)"
push_once
must "(b) le push refonctionne" 0 "$RC"
fill
obs "(b) marge rendue : pushs réussis avant le prochain échec" "15" "${FILL% *}"

# --- (c) Remède 2 : redémarrage du conteneur josh (même système de fichiers).
# L'image lance josh-proxy avec --gc : le regroupement tourne au démarrage, puis toutes
# les 60 minutes (bin/josh-proxy.rs : i % 60 == 0, pause de 60 s entre deux tours).
obs "(c) l'image lance déjà josh-proxy avec --gc" "oui" \
  "$("${COMPOSE[@]}" exec -T josh ps -ef 2>/dev/null | grep -q '[j]osh-proxy --gc' && echo oui || echo non)"
h="$(heads)"
t0=$SECONDS
"${COMPOSE[@]}" restart -t 3 josh >/dev/null 2>&1; resolve_ports; wait_josh
git -C "$WORK/c" remote set-url origin "$(view_url s19 "$FA")"   # le port hôte change
say "(c) redémarrage du conteneur en $((SECONDS - t0)) s"
for k in $(seq 1 15); do [ "$(packs)" -le 2 ] && break; sleep 1; done   # --gc tourne en tâche de fond
obs "(c) paquets juste après redémarrage (regroupement --gc au démarrage)" "1" "$(packs)"
must "(c) mêmes identifiants de vue avant et après redémarrage" "$h" "$(heads)"
push_once
must "(c) le push refonctionne après redémarrage" 0 "$RC"

# --- (d) Ce qui ne marche pas.
"${COMPOSE[@]}" exec -T josh s6-svc -r /run/service/josh >/dev/null 2>&1
for k in $(seq 1 30); do [ -z "$("${COMPOSE[@]}" ps -q --status running josh 2>/dev/null)" ] && break; sleep 1; done
obs "(d) redémarrer seulement le processus josh-proxy (s6-svc -r) dans le conteneur" "le conteneur entier s'arrête" \
  "$([ -z "$("${COMPOSE[@]}" ps -q --status running josh 2>/dev/null)" ] && echo "le conteneur entier s'arrête" || echo "le conteneur continue")"
"${COMPOSE[@]}" start josh >/dev/null 2>&1; resolve_ports; wait_josh
jx git -C /data/git/overlay repack -a -d -q
run git clone -q "$(view_url s19 "$FB")" "$WORK/x2"
obs "(d) regroupement naïf « git repack -a -d » (sans --cruft) à chaud" "dépôt interne corrompu : clone en échec" \
  "$([ "$RC" != 0 ] && echo "dépôt interne corrompu : clone en échec" || echo "clone réussi")"
say "preuve : $(grep1 'Could not read|corruption')"
josh_restart_clean   # rend un josh sain aux scénarios suivants
finish
