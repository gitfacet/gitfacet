#!/usr/bin/env bash
# godaddy-dns-audit.sh <zone>
# Lecture seule. Liste toute la zone (API GoDaddy v3, pages de 100) et sort en code 2 si un
# enregistrement existe déjà sur un nom que les racines OpenTofu veulent créer, avec la commande
# `tofu import` prête à copier. Entrées : GODADDY_API_TOKEN, GODADDY_API_URL.
set -euo pipefail
if (($# != 1)); then
  echo "usage : godaddy-dns-audit.sh <zone>" >&2
  exit 64
fi
: "${GODADDY_API_TOKEN:?GODADDY_API_TOKEN est vide}"
zone=$1
api=${GODADDY_API_URL:-https://api.godaddy.com/v3/domains}
managed='["@","www","git","staging","git-staging","demo","clerk","accounts"]'

all='[]' page=1
hdr=$(mktemp)
chmod 600 "$hdr"
trap 'rm -f "$hdr"' EXIT
printf 'Authorization: Bearer %s\n' "$GODADDY_API_TOKEN" > "$hdr"
while :; do
  body=$(curl -fsS --max-time 30 \
    -H "@$hdr" \
    -H 'Accept: application/json' \
    "$api/zones/$zone/dns-records?page=$page&pageSize=100")
  items=$(jq -c '.items // []' <<<"$body")
  all=$(jq -c --argjson i "$items" '. + $i' <<<"$all")
  if (($(jq length <<<"$items") < 100)); then break; fi
  page=$((page + 1))
done

{
  printf 'NOM\tTYPE\tVALEUR\tDURÉE\tRECORDID\n'
  jq -r '.[] | [.name, .type, .data, (.ttl | tostring), .recordId] | @tsv' <<<"$all"
} | column -t -s $'\t'

conflicts=$(jq -c --argjson m "$managed" '[.[] | select(.name as $n | $m | index($n))]' <<<"$all")
if (($(jq length <<<"$conflicts") > 0)); then
  echo
  echo "Enregistrements déjà présents sur des noms gérés par OpenTofu : à supprimer ou à reprendre." >&2
  echo "Remplacer <clé> par la clé de la table records (ex. web-route, gateway-verify) :" >&2
  jq -r --arg z "$zone" '.[] | "  \(.name) \(.type) -> tofu import '"'"'module.dns.restapi_object.record[\"<clé>\"]'"'"' /zones/\($z)/dns-records/\(.recordId)"' <<<"$conflicts" >&2
  exit 2
fi
echo "aucun conflit sur les noms gérés" >&2
