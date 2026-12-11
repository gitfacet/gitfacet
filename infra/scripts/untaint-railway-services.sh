#!/usr/bin/env bash
# untaint-railway-services.sh <tofu root dir>
# Before `tofu apply` in cd-saas.yml: clears the taint OpenTofu puts on a Railway service whose
# FIRST deployment failed, so the next apply updates that service in place.
#
# lachieh/railway 0.1.0 saves a new service in the state before waiting for its first deployment,
# then fails the apply when that deployment fails: OpenTofu marks the service tainted. The next plan
# would replace it, and the provider refuses to plan the replacement because the service still
# exists in Railway ("Railway resource already exists"): every later run would fail at plan. The
# service in Railway already has the configuration of the state, so untainting it is safe: the
# apply then updates it in place (new image or variables), which starts and waits for a new
# deployment. Only railway_service resources are untainted; nothing else is touched.
# It also undoes a deliberate `tofu taint` of a railway_service. That is harmless with this provider:
# such a replacement can never succeed anyway, since the creation is refused while the service
# exists in Railway; replacing a service means deleting it first (tofu destroy -target), not tainting it.
# A service whose latest deployment stays failed is caught after the apply by
# assert-railway-deployments.sh.
#
# Exit 0 when nothing was tainted or every taint was cleared, 1 otherwise.
set -euo pipefail
dir=${1:?usage: untaint-railway-services.sh <tofu root dir>}
tofu=${TOFU:-tofu}
tainted=$("$tofu" -chdir="$dir" show -json | jq -r '
  [.. | objects | select(.type? == "railway_service" and .tainted? == true) | .address] | .[]')
if [[ -z $tainted ]]; then
  echo "untaint-railway-services: no tainted Railway service in $dir"
  exit 0
fi
while IFS= read -r address; do
  "$tofu" -chdir="$dir" untaint -lock-timeout=10m "$address"
  msg="$address was tainted (its first Railway deployment failed): untainted, so this apply updates it in place instead of failing on a replacement Railway refuses."
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::notice title=Railway service untainted::$msg"; else echo "untaint-railway-services: $msg"; fi
done <<<"$tainted"
