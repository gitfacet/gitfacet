#!/usr/bin/env bash
# railway-deploy-logs.sh <tofu root dir> [lines]
# After a failed `tofu apply` or deployment check (cd-saas.yml, `if: failure()`): for every Railway
# service of the root whose latest deployment did not succeed, prints the end of its logs, so the
# next failure is readable from the job log.
#
# Which logs (deploy logs of a service that served traffic can hold customer data: user names,
# repository paths, tenant ids):
# - build logs: always (no traffic is involved);
# - deploy logs of a FAILED deployment: always (it never passed its health check, so it never
#   served traffic);
# - deploy logs of any other status (CRASHED after serving, REMOVED, still running…): printed in
#   staging only; in production, only the deployment id and status, to read in Railway.
# The environment comes from the root's folder name: only a root named "staging"
# (infra/envs/staging) counts as staging; every other root, infra/envs/prod included, is treated as
# production.
#
# Queries deployments and logs through Railway's public API (railway-gql.sh and
# railway-deployments.sh, the job's RAILWAY_API_TOKEN); when OpenTofu state holds no Railway
# service yet, runs a secret-free ProjectOrphans query (project services, volumes, and
# environments) to report unattached volumes or zero-instance stubs. No variable is ever
# requested. At most <lines> (default 100) lines per log. Never fails the job: every error is
# reported as a warning and the script exits 0.
set -uo pipefail
dir=${1:?usage: railway-deploy-logs.sh <tofu root dir> [lines]}
lines=${2:-100}
[[ $lines =~ ^[1-9][0-9]{0,2}$ ]] || lines=100
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"
# shellcheck source=infra/scripts/railway-deployments.sh
source "$here/railway-deployments.sh"
set +e
warn() { if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::warning title=Railway logs::$1"; else echo "railway-deploy-logs: $1" >&2; fi; }
if [[ $(basename "$dir") == staging ]]; then environment=staging; else environment=production; fi

if ! services=$(railway_state_services "$dir") || [[ -z $services ]]; then
  warn "no Railway service in the state of $dir: nothing to show"
  # A failed first apply can leave Railway stubs before OpenTofu records any service. Give the
  # operator a secret-free inventory of those stubs, while keeping this diagnostic best effort.
  project_json=$(${TOFU:-tofu} -chdir="$dir" show -json 2>/dev/null || true)
  project_id=$(jq -r '[.values.root_module.resources[]? | select(.type == "railway_project") | .values.id][0] // empty' <<<"$project_json" 2>/dev/null || true)
  [[ -n $project_id ]] || project_id=$(${TOFU:-tofu} -chdir="$dir" output -raw project_id 2>/dev/null || true)
  if [[ -n $project_id ]]; then
    # shellcheck disable=SC2016
    orphan_q='query ProjectOrphans($projectId: String!) { project(id: $projectId) { id services { edges { node { id name } } } volumes { edges { node { id name } } } environments { edges { node { id serviceInstances { edges { node { serviceId } } } volumeInstances { edges { node { volumeId serviceId } } } } } } } }'
    if orphan_data=$(railway_gql "$orphan_q" "$(jq -cn --arg projectId "$project_id" '{projectId: $projectId}')" 2>&1); then
      jq -r '
        def nodes: (.edges // []) | map(.node);
        ([.project.environments.edges[]?.node.serviceInstances | nodes | .[].serviceId] | unique) as $services
        | ([.project.environments.edges[]?.node.volumeInstances | nodes | map(select((.serviceId // "") != "")) | .[].volumeId] | unique) as $attached
        | ([.project.services | nodes[] | . as $s | select($services | index($s.id) | not) | "service \(.name) (\(.id)): zero service instances"]),
          ([.project.volumes | nodes[] | . as $v | select($attached | index($v.id) | not) | "volume \(.name) (\(.id)): unattached"])
        | .[]' <<<"$orphan_data" 2>/dev/null | while IFS= read -r line; do
          [[ -n $line ]] && echo "railway-deploy-logs: $line"
        done
    else
      warn "cannot query Railway orphan diagnostics"
    fi
  fi
  exit 0
fi

# GraphQL variables ($deploymentId…), not shell expansions.
# shellcheck disable=SC2016
build_q='query BuildLogs($deploymentId: String!, $limit: Int) { buildLogs(deploymentId: $deploymentId, limit: $limit) { timestamp severity message } }'
# shellcheck disable=SC2016
deploy_q='query DeploymentLogs($deploymentId: String!, $limit: Int) { deploymentLogs(deploymentId: $deploymentId, limit: $limit) { timestamp severity message } }'
format='.[] | "\(.timestamp // "") \(.severity // "") \(.message // "" | gsub("[\\r\\n]+"; " ") | .[0:500])"'

while IFS=$'\t' read -r name id env; do
  if ! latest=$(railway_latest_deployment "$id" "$env" 2>&1); then
    warn "$name: cannot list deployments (${latest//$'\n'/ })"
    continue
  fi
  read -r dep status <<<"$latest"
  if [[ -z ${dep:-} ]]; then
    echo "railway-deploy-logs: $name has no deployment"
    continue
  fi
  if [[ " $RAILWAY_DEPLOYMENT_HEALTHY " == *" $status "* ]]; then
    echo "railway-deploy-logs: $name: latest deployment $dep is $status"
    continue
  fi
  for kind in build deploy; do
    if [[ $kind == deploy && $status != FAILED && $environment == production ]]; then
      warn "$name: deployment $dep is $status: it may have served traffic, so its deploy logs can hold customer data and are not printed in production. Read them in Railway (deployment $dep)."
      continue
    fi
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
  dep='' status=''
done <<<"$services"
exit 0
