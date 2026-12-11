#!/usr/bin/env bash
# apex-plan-guard.sh <plan.json>
# Guard between plan and apply for envs/apex-bridge (infra-ci.yml, apply-apex-bridge).
# <plan.json> is the output of `tofu show -json <plan file>`. Refuses (exit 1, reasons on stderr)
# any delete or replace, and any create or update of a resource outside the allow-list: the apex
# record, the Railway verification TXT record and the zone SSL setting. Reads (data sources) and
# no-ops are accepted. Exit 0 prints the accepted changes, one per line.
set -euo pipefail

if (($# != 1)) || [[ ! -r $1 ]]; then
  echo "usage: apex-plan-guard.sh <plan.json>" >&2
  exit 64
fi

allowed='[
  "module.dns.cloudflare_dns_record.record[\"landing-route\"]",
  "module.dns.cloudflare_dns_record.record[\"landing-verify\"]",
  "module.edge.cloudflare_zone_setting.this[\"ssl\"]"
]'

refused=$(jq -r --argjson allowed "$allowed" '
  [.resource_changes[]? | {address, actions: .change.actions}
   | select(.actions != ["no-op"] and .actions != ["read"])
   | if (.actions | index("delete")) then "\(.address): \(.actions | join("+")) refused (no delete or replace)"
     elif (.address | IN($allowed[]) | not) then "\(.address): \(.actions | join("+")) refused (outside the allow-list)"
     else empty end] | .[]' "$1")
if [[ -n $refused ]]; then
  echo "apex-plan-guard: plan refused, nothing applied:" >&2
  printf '  %s\n' "$refused" >&2
  exit 1
fi
jq -r '.resource_changes[]? | select(.change.actions != ["no-op"] and .change.actions != ["read"])
  | "\(.address): \(.change.actions | join("+"))"' "$1"
