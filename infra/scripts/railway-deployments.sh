#!/usr/bin/env bash
# shellcheck shell=bash
# Shared helper to include via `source` (after railway-gql.sh): the Railway services of an OpenTofu
# root and the latest deployment of each. Used by assert-railway-deployments.sh (after a successful
# apply) and railway-deploy-logs.sh (after a failed one). Requests deployments only, never variables.
#
#   railway_state_services <tofu root dir>
#     One line per managed railway_service of the root's state: "<name>\t<railway id>\t<environment id>".
#     Fails when the state cannot be read. Uses $TOFU (default tofu).
#   railway_latest_deployment <service id> <environment id>
#     Prints "<deployment id> <status>" of the service's newest deployment, or nothing when it has
#     none. Fails when Railway cannot be read (railway_gql already retries 429, 5xx and network errors).
#
# Deployment statuses (Railway's public API, enum DeploymentStatus): BUILDING, CRASHED, DEPLOYING,
# FAILED, INITIALIZING, NEEDS_APPROVAL, QUEUED, REMOVED, REMOVING, SKIPPED, SLEEPING, SUCCESS,
# WAITING. lachieh/railway 0.1.0 (internal/provider/engine.go, waitForDeployment) treats SUCCESS,
# SLEEPING and SKIPPED as done and FAILED, CRASHED and REMOVED as failed; so do these scripts.
# shellcheck disable=SC2034 # read by the scripts that source this file
RAILWAY_DEPLOYMENT_HEALTHY="SUCCESS SLEEPING SKIPPED"
# shellcheck disable=SC2034
RAILWAY_DEPLOYMENT_BAD="FAILED CRASHED REMOVED"

# Same query as lachieh/railway 0.1.0 (internal/railwayapi/deployments.go): newest deployment first.
# GraphQL variables ($input…), not shell expansions.
# shellcheck disable=SC2016
railway_deployments_query='query Deployments($input: DeploymentListInput!, $first: Int) { deployments(input: $input, first: $first) { edges { node { id status createdAt } } } }'

railway_state_services() {
  local json
  json=$(${TOFU:-tofu} -chdir="$1" show -json 2>/dev/null) || return 1
  jq -r '[.. | objects | select(.type? == "railway_service" and .mode? == "managed")
           | {name: .values.name, id: .values.railway_id, env: .values.environment_id}
           | select(.id != null and .id != "" and .env != null)]
          | .[] | [.name, .id, .env] | @tsv' <<<"$json" 2>/dev/null
}

railway_latest_deployment() {
  local vars out
  vars=$(jq -cn --arg s "$1" --arg e "$2" '{input: {serviceId: $s, environmentId: $e}, first: 1}')
  out=$(railway_gql "$railway_deployments_query" "$vars") || return 1
  jq -er '.deployments.edges | if length == 0 then "" else (.[0].node | "\(.id) \(.status)") end' <<<"$out" || return 1
}
