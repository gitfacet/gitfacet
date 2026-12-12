#!/usr/bin/env bash
# stress-teardown-guard.sh <plan.json>
# Used by .github/workflows/stress.yml before turning the stress environment off
# (`tofu plan -var active=false`, then `tofu show -json`). Accepts the plan only when its single
# kind of change is the removal of the run's gateway and its Railway address: never the project,
# the Clerk objects, or anything else. Exit 0 when accepted, 1 otherwise (refused changes listed).
set -euo pipefail
(($# == 1)) || { echo "usage: stress-teardown-guard.sh <plan.json>" >&2; exit 64; }
refused=$(jq -r '.resource_changes[]
  | select(.change.actions != ["no-op"] and .change.actions != ["read"])
  | select((.change.actions == ["delete"] and
      (.address == "railway_service.gateway" or .address == "railway_service_domain.gateway")) | not)
  | "\(.address): \(.change.actions | join(", "))"' "$1")
if [[ -n $refused ]]; then
  echo "stress-teardown-guard: refused, the plan changes more than the run's gateway:" >&2
  echo "$refused" >&2
  exit 1
fi
echo "stress-teardown-guard: accepted (only the run's gateway is removed)"
