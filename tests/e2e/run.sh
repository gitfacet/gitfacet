#!/usr/bin/env bash
# Banc de bout en bout : client git → passerelle Rust de server/ → josh-proxy durci → amont.
# Usage : tests/e2e/run.sh            tous les scénarios
#         tests/e2e/run.sh 04 08      seulement les scénarios cités (par numéro)
# Variable : STRICT_OBSERVATIONS=1 → un écart d'observation rend aussi un code non nul.
# Code de sortie : 0 si toutes les propriétés DOIT TENIR tiennent (les ÉCARTS à la spécification
# sont comptés à part et ne font pas échouer), 1 sinon, 3 si l'environnement ne démarre pas.
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
case "${1:-}" in
  up|reset|inspect|proxy-test|self-test|down)
    exec bash "$HERE/lib/proxy_cli.sh" "$@"
    ;;
esac
. "$HERE/lib/e2e.sh"

SCENARIOS=()
if [ $# -eq 0 ]; then
  # Scénarios en cours, lancés seulement si on les cite (voir README) : 13 (identité oidc à adapter).
  for f in "$HERE"/scenarios/[0-9][0-9]-*.sh; do
    case "$(basename "$f")" in 13-*) continue ;; esac
    SCENARIOS+=("$f")
  done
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
echo "Environnement prêt en $((SECONDS - start_env)) s (josh-proxy $JOSH_TAG, passerelle construite depuis server/ avec rust:$RUST_TAG)"

for s in "${SCENARIOS[@]}"; do
  id="$(basename "$s" | cut -c1-2)"
  { time bash "$s" 2>&1; } 2>"$WORK/time-$id"
  rc=$?
  tail -1 "$WORK/time-$id" >"$WORK/dur-$id"
  if ! grep -q "^$id|" "$RESULTS_FILE"; then
    printf '%s|?|ERREUR|scénario interrompu (code %s)|-|-|-\n' "$id" "$rc" >>"$RESULTS_FILE"
  fi
done

echo
echo "===================================== RÉSULTATS ====================================="
echo "N°  CATÉGORIE         RÉSULTAT     DURÉE  DOIT TENIR  OBS.  ÉCARTS  CE QUI EST VÉRIFIÉ"
fail=0; ecart_obs=0; ecarts=0
while IFS='|' read -r id kind status desc must o e; do
  d="$(cat "$WORK/dur-$id" 2>/dev/null || echo '?')"
  printf '%-3s %-17s %-10s %6ss  %-10s  %-5s %-7s %s\n' "$id" "$kind" "$status" "$d" "$must" "$o" "$e" "$desc"
  case "$status" in ECHEC|ERREUR) fail=1 ;; ECART-OBS) ecart_obs=1 ;; esac
  case "$e" in ''|*[!0-9]*) ;; *) ecarts=$((ecarts + e)) ;; esac
done <"$RESULTS_FILE"
echo "====================================================================================="
echo "OK = tout est conforme ; ECHEC = une propriété DOIT TENIR est fausse ;"
echo "ECART-OBS = une observation diffère de la valeur consignée ;"
echo "ÉCARTS = différences avec la spécification du MVP (openspec/), consignées, jamais masquées : $ecarts au total."

code=0
[ "$fail" = 1 ] && code=1
[ "$fail" = 0 ] && [ "$ecart_obs" = 1 ] && [ "${STRICT_OBSERVATIONS:-0}" = 1 ] && code=4
echo "Code de sortie : $code"
exit "$code"
