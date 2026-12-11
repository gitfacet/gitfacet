#!/usr/bin/env bash
# assert-railway-deployments.sh <tofu root dir>
# Right after a successful full `tofu apply` in cd-saas.yml: refuses the deployment while the latest
# Railway deployment of a service of the root is known to be bad.
#
# Why: when a service's settings in OpenTofu already equal what Railway has (same image, same
# variables), lachieh/railway 0.1.0 sends nothing, starts no deployment and waits for nothing, so
# the apply succeeds while that service's latest deployment can still be FAILED (for example after
# untaint-railway-services.sh, on a re-run of the same images).
#
# Conservative, so that it never fails a good deployment:
# - fails only on FAILED, CRASHED or REMOVED (the statuses the provider itself treats as failed);
# - SUCCESS, SLEEPING and SKIPPED pass; any other status (still building, queued, unknown…) and a
#   service with no deployment pass with a warning;
# - fails closed when the state or Railway cannot be read: Railway is asked RAILWAY_HEALTH_ATTEMPTS
#   times (default 3), RAILWAY_HEALTH_DELAY seconds apart (default 10), each request itself retried
#   on 429, 5xx and network errors (railway-gql.sh).
# Requests deployments only (railway-deployments.sh), never variables or logs.
set -uo pipefail
dir=${1:?usage: assert-railway-deployments.sh <tofu root dir>}
attempts=${RAILWAY_HEALTH_ATTEMPTS:-3}
delay=${RAILWAY_HEALTH_DELAY:-10}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"
# shellcheck source=infra/scripts/railway-deployments.sh
source "$here/railway-deployments.sh"
set +e
note() { # note <error|warning|notice> <message>
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::$1 title=Railway deployments::$2"; else echo "assert-railway-deployments: $1: $2"; fi
}

if ! services=$(railway_state_services "$dir") || [[ -z $services ]]; then
  note error "cannot read the Railway services of $dir from the state: the deployment cannot be checked"
  exit 1
fi
rc=0
while IFS=$'\t' read -r name id env; do
  latest='' ok=false
  for ((i = 1; i <= attempts; i++)); do
    if latest=$(railway_latest_deployment "$id" "$env" 2>/dev/null); then ok=true; break; fi
    ((i < attempts)) && sleep "$delay"
  done
  if [[ $ok != true ]]; then
    note error "$name: cannot read its latest deployment from Railway after $attempts attempts: the deployment cannot be checked"
    rc=1
    continue
  fi
  read -r dep status <<<"$latest"
  if [[ -z ${dep:-} ]]; then
    note warning "$name has no deployment in Railway"
  elif [[ " $RAILWAY_DEPLOYMENT_BAD " == *" $status "* ]]; then
    note error "$name: latest deployment $dep is $status although the apply succeeded (nothing changed, so no new deployment was started). The next step prints its logs; fix the cause and deploy again."
    rc=1
  elif [[ " $RAILWAY_DEPLOYMENT_HEALTHY " == *" $status "* ]]; then
    echo "assert-railway-deployments: $name: latest deployment $dep is $status"
  else
    note warning "$name: latest deployment $dep is $status, not $RAILWAY_DEPLOYMENT_HEALTHY: not refused, check it if it does not settle"
  fi
  dep='' status=''
done <<<"$services"
exit "$rc"
