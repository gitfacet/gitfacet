#!/usr/bin/env bash
# ghcr-assert-private.sh <image repo> <digest>
#   e.g. ghcr-assert-private.sh gitfacet/gitfacet-web sha256:…
# Verifies that a GitHub Container Registry image is private: an anonymous pull of its manifest
# must be denied. Exits 1 if the manifest is readable without authentication.
set -euo pipefail
if (($# != 2)); then
  echo "usage: ghcr-assert-private.sh <owner/name> <sha256:…>" >&2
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
  echo "ghcr-assert-private: ghcr.io/$repo@$digest is readable anonymously: image is PUBLIC" >&2
  exit 1
fi
echo "ghcr-assert-private: ghcr.io/$repo denied anonymously (HTTP $status): image is private"
