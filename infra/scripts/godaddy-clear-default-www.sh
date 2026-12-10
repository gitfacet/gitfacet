#!/usr/bin/env bash
# godaddy-clear-default-www.sh <zone>
# Supprime uniquement le CNAME parking par défaut GoDaddy sur `www` (`@` ou `<zone>`),
# si présent, avant `tofu apply` de infra/envs/site. Conserve tout autre enregistrement `www`
# (ex. la cible Railway déjà gérée). Entrées : GODADDY_API_TOKEN, GODADDY_API_URL.
set -euo pipefail

if (($# != 1)); then
  echo "usage : godaddy-clear-default-www.sh <zone>" >&2
  exit 64
fi
: "${GODADDY_API_TOKEN:?GODADDY_API_TOKEN est vide}"

zone=$1
api=${GODADDY_API_URL:-https://api.godaddy.com/v3/domains}

hdr=$(mktemp)
resp=$(mktemp)
chmod 600 "$hdr" "$resp"
trap 'rm -f "$hdr" "$resp"' EXIT
printf 'Authorization: Bearer %s\n' "$GODADDY_API_TOKEN" >"$hdr"

curl -fsS --max-time 30 \
  -H "@$hdr" \
  -H 'Accept: application/json' \
  "$api/zones/$zone/dns-records?type=CNAME&name=www&pageSize=100" >"$resp"

ids=$(python3 - "$zone" "$resp" <<'PY'
import json, sys

zone = sys.argv[1].strip().rstrip(".").lower()
with open(sys.argv[2], encoding="utf-8") as f:
    doc = json.load(f)

for r in doc.get("items") or []:
    if (r.get("name") or "").strip().lower() != "www":
        continue
    if (r.get("type") or "").strip().upper() != "CNAME":
        continue
    data = (r.get("data") or "").strip().rstrip(".").lower()
    rid = r.get("recordId") or ""
    if data in ("@", zone) and rid:
        print(f"{rid}\t{r.get('data', '')}")
PY
)

if [[ -n $ids ]]; then
  while IFS=$'\t' read -r rid target; do
    [[ -n $rid ]] || continue
    echo "Suppression du CNAME par défaut GoDaddy sur www ($target, recordId=$rid)"
    curl -fsS --max-time 30 -X DELETE -H "@$hdr" \
      "$api/zones/$zone/dns-records/$rid" >/dev/null
  done <<<"$ids"
else
  echo "Aucun CNAME par défaut GoDaddy à nettoyer sur www.$zone"
fi
