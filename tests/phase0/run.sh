#!/usr/bin/env bash
# Banc de test phase 0 : vérifie les hypothèses josh dont dépend git-acl.
# Usage : tests/phase0/run.sh            tous les scénarios
#         tests/phase0/run.sh 06 07      seulement les scénarios cités (par numéro)
# Variable : STRICT_OBSERVATIONS=1 → un écart d'observation rend aussi un code non nul.
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
. "$HERE/lib/common.sh"

SCENARIOS=()
if [ $# -eq 0 ]; then
  for f in "$HERE"/scenarios/[0-9][0-9]-*.sh; do SCENARIOS+=("$f"); done
else
  for n in "$@"; do
    f="$(ls "$HERE"/scenarios/"$n"-*.sh 2>/dev/null | head -1)"
    [ -n "$f" ] || { echo "scénario introuvable : $n" >&2; exit 2; }
    SCENARIOS+=("$f")
  done
fi

RESULTS_FILE="$WORK/results"; : >"$RESULTS_FILE"
export RESULTS_FILE GITACL_ENV_MANAGED=1

on_exit() { env_down; cleanup_work; }
trap on_exit EXIT
trap 'exit 130' INT TERM

env_down
TIMEFORMAT='%R'
start_env=$SECONDS
env_up || { echo "Impossible de démarrer l'environnement." >&2; exit 3; }
echo "Environnement prêt en $((SECONDS - start_env)) s (josh-proxy $JOSH_TAG@${JOSH_DIGEST:0:19}…)"

for s in "${SCENARIOS[@]}"; do
  id="$(basename "$s" | cut -c1-2)"
  { time bash "$s" 2>&1; } 2>"$WORK/time-$id"
  rc=$?
  tail -1 "$WORK/time-$id" >"$WORK/dur-$id"
  if ! grep -q "^$id|" "$RESULTS_FILE"; then
    printf '%s|?|ERREUR|scénario interrompu (code %s)|-|-\n' "$id" "$rc" >>"$RESULTS_FILE"
  fi
done

echo
echo "================================ RÉSULTATS ================================"
# En-tête écrit à la main : printf compte les octets, pas les lettres accentuées.
echo "N°  CATÉGORIE         RÉSULTAT     DURÉE  DOIT TENIR  OBS.  CE QUI EST VÉRIFIÉ"
fail=0; ecart=0
while IFS='|' read -r id kind status desc must o; do
  d="$(cat "$WORK/dur-$id" 2>/dev/null || echo '?')"
  printf '%-3s %-17s %-8s %8ss  %-10s  %-5s %s\n' "$id" "$kind" "$status" "$d" "$must" "$o" "$desc"
  case "$status" in ECHEC|ERREUR) fail=1 ;; ECART) ecart=1 ;; esac
done <"$RESULTS_FILE"
echo "==========================================================================="
echo "OK = tout est conforme ; ECHEC = une propriété DOIT TENIR est fausse ;"
echo "ECART = une observation diffère de la valeur consignée (comportement de josh changé)."

code=0
[ "$fail" = 1 ] && code=1
[ "$fail" = 0 ] && [ "$ecart" = 1 ] && [ "${STRICT_OBSERVATIONS:-0}" = 1 ] && code=4
echo "Code de sortie : $code"
exit "$code"
