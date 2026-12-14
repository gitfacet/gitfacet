#!/usr/bin/env bash
# stress-teardown-guard.sh <plan.json>
# Accept only removal of the run's OIDC service/domain and gateway/domain. The project remains
# protected by prevent_destroy and no unrelated change may pass.
set -euo pipefail
(($# == 1)) || { echo "usage: $0 <plan.json>" >&2; exit 64; }
refused=$(jq -r '.resource_changes[]
  | select(.change.actions != ["no-op"] and .change.actions != ["read"])
  | select((.change.actions == ["delete"] and
      (.address == "railway_service.gateway" or .address == "railway_service_domain.gateway" or
       .address == "railway_service.oidc" or .address == "railway_service_domain.oidc")) | not)
  | "\(.address): \(.change.actions | join(", "))"' "$1")
if [[ -n $refused ]]; then
  echo "stress-teardown-guard: refused, the plan changes more than the run's OIDC and gateway services:" >&2
  echo "$refused" >&2
  exit 1
fi
echo "stress-teardown-guard: accepted (only the run's OIDC and gateway services are removed)"
