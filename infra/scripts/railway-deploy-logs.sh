#!/usr/bin/env bash
# railway-deploy-logs.sh <tofu root dir> [lines]
# After a failed `tofu apply` (cd-saas.yml, `if: failure()`): prints the last build and deploy
# log lines of the latest deployment of every Railway service in the root's state whose latest
# deployment did not succeed, so the next failure is readable from the job log.
#
# Reads only deployments and their logs through Railway's public API (railway-gql.sh, the job's
# RAILWAY_API_TOKEN): no variable is ever requested. At most <lines> (default 100) lines per log.
# Never fails the job: every error is reported as a warning and the script exits 0.
set -uo pipefail
dir=${1:?usage: railway-deploy-logs.sh <tofu root dir> [lines]}
lines=${2:-100}
[[ $lines =~ ^[1-9][0-9]{0,2}$ ]] || lines=100
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"
set +e
warn() { if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::warning title=Railway logs::$1"; else echo "railway-deploy-logs: $1" >&2; fi; }

services=$(${TOFU:-tofu} -chdir="$dir" show -json 2>/dev/null | jq -c '
  [.. | objects | select(.type? == "railway_service" and .mode? == "managed")
   | {name: .values.name, id: .values.railway_id, env: .values.environment_id}
   | select(.id != null and .id != "" and .env != null)]') || services=''
if [[ -z $services || $services == '[]' ]]; then
  warn "no Railway service in the state of $dir: nothing to show"
  exit 0
fi

# GraphQL variables ($input, $first…), not shell expansions.
# shellcheck disable=SC2016
deployments_q='query Deployments($input: DeploymentListInput!, $first: Int) { deployments(input: $input, first: $first) { edges { node { id status createdAt } } } }'
# shellcheck disable=SC2016
build_q='query BuildLogs($deploymentId: String!, $limit: Int) { buildLogs(deploymentId: $deploymentId, limit: $limit) { timestamp severity message } }'
# shellcheck disable=SC2016
deploy_q='query DeploymentLogs($deploymentId: String!, $limit: Int) { deploymentLogs(deploymentId: $deploymentId, limit: $limit) { timestamp severity message } }'
format='.[] | "\(.timestamp // "") \(.severity // "") \(.message // "" | gsub("[\\r\\n]+"; " ") | .[0:500])"'

while IFS=$'\t' read -r name id env; do
  vars=$(jq -cn --arg s "$id" --arg e "$env" '{input: {serviceId: $s, environmentId: $e}, first: 1}')
  if ! latest=$(railway_gql "$deployments_q" "$vars" 2>&1); then
    warn "$name: cannot list deployments (${latest//$'\n'/ })"
    continue
  fi
  read -r dep status < <(jq -r '.deployments.edges[0].node | "\(.id // "") \(.status // "")"' <<<"$latest" 2>/dev/null)
  if [[ -z ${dep:-} ]]; then
    echo "railway-deploy-logs: $name has no deployment"
    continue
  fi
  case $status in
    SUCCESS | SLEEPING | SKIPPED)
      echo "railway-deploy-logs: $name: latest deployment $dep is $status"
      continue
      ;;
  esac
  for kind in build deploy; do
    if [[ $kind == build ]]; then q=$build_q field=buildLogs; else q=$deploy_q field=deploymentLogs; fi
    [[ -n ${GITHUB_ACTIONS:-} ]] && echo "::group::$name: $kind logs of deployment $dep ($status), last $lines lines"
    [[ -z ${GITHUB_ACTIONS:-} ]] && echo "== $name: $kind logs of deployment $dep ($status), last $lines lines"
    if out=$(railway_gql "$q" "$(jq -cn --arg d "$dep" --argjson l "$lines" '{deploymentId: $d, limit: $l}')" 2>&1); then
      jq -r --arg f "$field" ".[\$f] // [] | $format" <<<"$out" 2>/dev/null | tail -n "$lines"
    else
      warn "$name: cannot read the $kind logs of $dep (${out//$'\n'/ })"
    fi
    [[ -n ${GITHUB_ACTIONS:-} ]] && echo "::endgroup::"
  done
done < <(jq -r '.[] | [.name, .id, .env] | @tsv' <<<"$services")
exit 0
