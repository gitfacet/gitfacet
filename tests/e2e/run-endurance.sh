#!/usr/bin/env bash
# Banc d'endurance (#16) : l'image tout-en-un (dist/) tient une longue série d'écritures sans
# que le dépôt interne de josh-proxy dépasse sa limite de 32 paquets d'objets.
#
# josh-proxy r26.08.28 ne lit plus son dépôt au-delà de 32 paquets (« The slotmap turned out to be
# too small with 32 entries ») ; chaque clone en ajoute un, chaque push deux. La passerelle les
# regroupe elle-même (GITACL_JOSH_DIR posé par entrypoint.sh, seuils 20 et 28) : aucun
# regroupement n'est fait par ce banc.
#
# Déroulé : conteneur durci (mêmes options que la porte de sécurité) devant un amont Git local ;
# N tours (défaut 45) d'un clone neuf puis d'un push par une identité autorisée.
# Vérifie : tous les clones et pushs réussissent, l'amont reçoit N commits, jamais plus de 28
# paquets observés, au moins une ligne « regroupement des paquets de josh » dans le journal,
# aucune ligne « slotmap ».
#
# Usage : tests/e2e/run-endurance.sh
#   ENDURANCE_ROUNDS=45     nombre de tours
#   ENDURANCE_IMAGE=…       image déjà construite (sinon dist/assemble.sh + docker build)
#   KEEP=1                  garde le conteneur et l'amont à la fin
set -u -o pipefail

export GITACL_CORE_PROJECT="${GITACL_CORE_PROJECT:-gitacl-endurance}"
export CORE_WORK="${CORE_WORK:-$(cd "$(dirname "$0")" && pwd)/.work/endurance}"
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"

ROUNDS="${ENDURANCE_ROUNDS:-45}"
HARD=28
CONT=gitacl-endurance
JOSH_DIR=/tmp/josh-data
LOG="$WORK/container.log"

endurance_down() {
  docker logs "$CONT" >"$LOG" 2>&1 || true
  if [ -z "${KEEP:-}" ]; then
    docker rm -f "$CONT" >/dev/null 2>&1
    compose down -v -t 3 >/dev/null 2>&1
  fi
}
trap endurance_down EXIT

fail() { echo "endurance : $*" >&2; exit 1; }

# --- Image ---
IMAGE="${ENDURANCE_IMAGE:-}"
if [ -z "$IMAGE" ]; then
  IMAGE=git-acl-dist:endurance
  echo "Construction de ${IMAGE}…"
  rm -rf "$WORK/dist"
  "$REPO_ROOT/dist/assemble.sh" "$WORK/dist" >"$WORK/assemble.log" 2>&1 \
    || { tail -20 "$WORK/assemble.log" >&2; fail "assemblage de l'image"; }
  docker build -q -t "$IMAGE" "$WORK/dist" >"$WORK/build.log" 2>&1 \
    || { tail -20 "$WORK/build.log" >&2; fail "construction de l'image"; }
fi

# --- Amont et jeu de données ---
echo "Démarrage de l'amont ($PROJECT)…"
compose up -d --build --quiet-pull upstream >"$WORK/compose-up.log" 2>&1 \
  || { cat "$WORK/compose-up.log" >&2; fail "démarrage de l'amont"; }
seed_build "$WORK/seed" $'version: 2\ngrants:\n  "@all": read' $'\n  "@all": read'
up_exec new-repo private depot >/dev/null 2>&1 || compose exec -T upstream new-repo private depot >/dev/null
up_exec sh -c "cat >/tmp/seed.bundle && git -C $REPO_PATH fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" \
  <"$WORK/seed.bundle" || fail "chargement du jeu de données"
BASE_COUNT="$(up_count)"

# --- Conteneur tout-en-un durci (options de la porte de sécurité) ---
docker rm -f "$CONT" >/dev/null 2>&1
docker run -d --name "$CONT" \
  --read-only \
  --tmpfs /tmp:rw,noexec,nosuid,nodev,size=1g,uid=2001,gid=2001,mode=0700 \
  --cap-drop=ALL \
  --security-opt=no-new-privileges:true \
  --user 2001:2001 \
  --pids-limit 256 --memory 1g \
  --network "${PROJECT}_default" \
  -p 127.0.0.1::8080 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITACL_REPO=private/depot -e UPSTREAM_BACKEND=local-git \
  -e JOSH_REMOTE=http://upstream:80 \
  -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
  "$IMAGE" >/dev/null || fail "démarrage du conteneur"
port="$(docker port "$CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
GW="http://127.0.0.1:$port"
# shellcheck disable=SC2034 # lu par clone (core/lib.sh)
URL="$GW/private/depot.git"
for _ in $(seq 1 120); do
  [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready")" = 200 ] && break
  sleep 0.5
done
[ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready")" = 200 ] \
  || { docker logs "$CONT" 2>&1 | tail -20 >&2; fail "conteneur pas prêt"; }

packs() {
  docker exec "$CONT" sh -c "ls '$JOSH_DIR/overlay/objects/pack' 2>/dev/null | grep -c '\.pack\$'" | tr -d '\r'
}

# --- Tours ---
# shellcheck disable=SC2034 # lu par D (core/lib.sh)
SC=endurance
max=0 clones=0 pushes=0 failures=0
echo "Endurance : $ROUNDS clones et $ROUNDS pushs…"
for i in $(seq 1 "$ROUNDS"); do
  if clone alice "r$i"; then clones=$((clones + 1)); else
    failures=$((failures + 1)); echo "  tour $i : clone en échec" >&2; printf '%s\n' "$OUT" | tail -5 >&2
  fi
  n="$(packs)"; [ "${n:-0}" -gt "$max" ] && max="$n"
  if [ -d "$(D "r$i")/.git" ]; then
    put "r$i" dev/endurance.md "tour $i"
    commit "r$i" "endurance : tour $i"
    if push alice "r$i"; then pushes=$((pushes + 1)); else
      failures=$((failures + 1)); echo "  tour $i : push en échec" >&2; printf '%s\n' "$OUT" | tail -5 >&2
    fi
  fi
  n="$(packs)"; [ "${n:-0}" -gt "$max" ] && max="$n"
  rm -rf "$(D "r$i")"
  [ $((i % 5)) -eq 0 ] && echo "  tour $i : $n paquets (max $max)"
done

# Miroir de josh (copie de l'amont, non regroupée par la passerelle) : relevé pour information.
mirror="$(docker exec "$CONT" sh -c "ls '$JOSH_DIR/mirror/objects/pack' 2>/dev/null | grep -c '\.pack\$'" | tr -d '\r')"
docker logs "$CONT" >"$LOG" 2>&1
repacks="$(grep -c 'regroupement des paquets de josh' "$LOG")"
slotmap="$(grep -ci 'slotmap' "$LOG")"
added=$(( $(up_count) - BASE_COUNT ))

echo
echo "clones réussis      : $clones/$ROUNDS"
echo "pushs réussis       : $pushes/$ROUNDS"
echo "commits dans l'amont: $added"
echo "paquets (maximum)   : $max (limite $HARD)"
echo "paquets du miroir   : ${mirror:-?} (information)"
echo "regroupements       : $repacks"
echo "lignes « slotmap »  : $slotmap"

ok=1
[ "$clones" -eq "$ROUNDS" ] && [ "$pushes" -eq "$ROUNDS" ] && [ "$failures" -eq 0 ] || { echo "ÉCHEC : opérations en échec" >&2; ok=0; }
[ "$added" -eq "$ROUNDS" ] || { echo "ÉCHEC : $added commits dans l'amont, $ROUNDS attendus" >&2; ok=0; }
[ "$max" -le "$HARD" ] || { echo "ÉCHEC : $max paquets observés (> $HARD)" >&2; ok=0; }
[ "$repacks" -ge 1 ] || { echo "ÉCHEC : aucun regroupement journalisé" >&2; ok=0; }
[ "$slotmap" -eq 0 ] || { echo "ÉCHEC : josh a saturé (slotmap)" >&2; grep -i slotmap "$LOG" | head -3 >&2; ok=0; }
[ "$ok" -eq 1 ] && echo "endurance : OK"
[ "$ok" -eq 1 ]
