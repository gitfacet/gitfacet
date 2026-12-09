#!/usr/bin/env bash
# ghcr-assert-private.sh <dépôt d'image> <empreinte>
#   ex. ghcr-assert-private.sh eltonio450/gitfacet-web sha256:…
# Prouve qu'une image du registre GitHub est privée : un tirage anonyme de son manifeste doit
# être refusé. Code 1 si le manifeste est lisible sans identité.
set -euo pipefail
if (($# != 2)); then
  echo "usage : ghcr-assert-private.sh <propriétaire/nom> <sha256:…>" >&2
  exit 64
fi
repo=$1 digest=$2
token=$(curl -sS --max-time 30 "https://ghcr.io/token?scope=repository:${repo}:pull" | jq -r '.token // empty' 2>/dev/null || true)
headers=(-H 'Accept: application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json')
hdr=''
if [[ -n $token ]]; then
  hdr=$(mktemp)
  chmod 600 "$hdr"
  printf 'Authorization: Bearer %s\n' "$token" > "$hdr"
  headers+=(-H "@$hdr")
fi
status=0
status=$(curl -sS -o /dev/null -w '%{http_code}' --max-time 30 "${headers[@]}" "https://ghcr.io/v2/${repo}/manifests/${digest}") || true
rm -f "$hdr"
if [[ $status == 200 ]]; then
  echo "ghcr-assert-private : ghcr.io/$repo@$digest est lisible sans identité : image PUBLIQUE" >&2
  exit 1
fi
echo "ghcr-assert-private : ghcr.io/$repo refusé sans identité (HTTP $status) : image privée"
