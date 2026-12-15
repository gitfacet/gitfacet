#!/usr/bin/env bash
# create-tfstate-db.sh [--print-only] [--print]
#
# Postgres database storing OpenTofu state (Railway project `gitfacet-tfstate`). Every step uses
# "lookup, else create": two consecutive runs produce the same connection string, and the second
# sends zero mutations.
#
#   (default)     "ensure" mode: creates whatever is missing
#   --print-only  creates nothing; exit code 3 if the database does not exist (for PR plans)
#   --print       outside GitHub Actions, prints the PG_CONN_STR=… line (otherwise silent)
#
# Inputs: RAILWAY_API_TOKEN (required), RAILWAY_WORKSPACE_ID, TFSTATE_PROJECT_NAME,
#         RAILWAY_GRAPHQL_ENDPOINT, TFSTATE_SKIP_WAIT=1 (never wait for the database),
#         TFSTATE_WAIT=1 (wait even when nothing was created), TFSTATE_PSQL (psql binary, default psql),
#         TFSTATE_DOCKER (docker binary, default docker), TFSTATE_CLIENT_IMAGE (psql image used
#         when psql is missing; default postgres:17-alpine pinned by digest),
#         TFSTATE_WAIT_SECONDS (default 300).
#
# Waiting: only when this run created or first deployed something (or TFSTATE_WAIT=1), the script
# polls `select 1` for up to 5 minutes, with psql, or with psql in a throwaway container when psql
# is missing (self-hosted runners guarantee docker, not psql: tests/ci/tasks.sh, PREREQS). The
# connection, password included, goes through libpq's PG* environment variables, never a command
# line. An existing database is not polled: the next step (`tofu init` on the pg backend) connects
# to it and reports its own error. When a wait is needed and neither psql nor docker is installed,
# the script fails at once (exit 6); on timeout it prints the last probe error (exit 5).
# Under GitHub Actions: masks the password and connection string before any other output, then
# writes PG_CONN_STR to $GITHUB_ENV.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/../scripts/railway-gql.sh"

print_only=0 print=0
for arg in "$@"; do
  case $arg in
    --print-only) print_only=1 ;;
    --print) print=1 ;;
    *) echo "usage: create-tfstate-db.sh [--print-only] [--print]" >&2; exit 64 ;;
  esac
done

workspace=${RAILWAY_WORKSPACE_ID:-0bd3c23c-5f19-401e-9671-801c378e8e30}
project_name=${TFSTATE_PROJECT_NAME:-gitfacet-tfstate}
image=${TFSTATE_POSTGRES_IMAGE:-ghcr.io/railwayapp-templates/postgres-ssl:17}
in_actions=0
if [[ -n ${GITHUB_ACTIONS:-} ]]; then in_actions=1; fi

# Progress messages are buffered until the password has been masked.
messages=()
note() { messages+=("$*"); }
absent() {
  echo "state database missing: run the script without --print-only ($*)" >&2
  exit 3
}

# 1. Project
# shellcheck disable=SC2016 # $ tokens are GraphQL variables
data=$(railway_gql 'query Projects($ws: String!) { projects(workspaceId: $ws) { edges { node { id name environments { edges { node { id name } } } services { edges { node { id name } } } } } } }' \
  "$(jq -cn --arg ws "$workspace" '{ws: $ws}')")
project=$(jq -c --arg n "$project_name" '[.projects.edges[].node | select(.name == $n)]' <<<"$data")
case $(jq length <<<"$project") in
  0)
    ((print_only)) && absent "project $project_name"
    # shellcheck disable=SC2016 # $ tokens are GraphQL variables
    created=$(railway_gql 'mutation ProjectCreate($input: ProjectCreateInput!) { projectCreate(input: $input) { id name environments { edges { node { id name } } } services { edges { node { id name } } } } }' \
      "$(jq -cn --arg n "$project_name" --arg ws "$workspace" '{input: {name: $n, workspaceId: $ws, defaultEnvironmentName: "production", isPublic: false}}')")
    project=$(jq -c '.projectCreate' <<<"$created")
    note "project $project_name created"
    ;;
  1) project=$(jq -c '.[0]' <<<"$project") ;;
  *) echo "create-tfstate-db: multiple projects named $project_name" >&2; exit 4 ;;
esac
project_id=$(jq -r '.id' <<<"$project")
env_id=$(jq -r '[.environments.edges[].node | select(.name == "production")][0].id // empty' <<<"$project")
[[ -n $env_id ]] || { echo "create-tfstate-db: production environment not found" >&2; exit 4; }

# 2. Postgres service (password generated only on creation)
service_id=$(jq -r '[.services.edges[].node | select(.name == "postgres")][0].id // empty' <<<"$project")
if [[ -z $service_id ]]; then
  ((print_only)) && absent "postgres service"
  password=$(openssl rand -hex 24)
  if ((in_actions)); then echo "::add-mask::$password"; fi
  vars=$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg img "$image" --arg pw "$password" '{input: {
    projectId: $p, environmentId: $e, name: "postgres", source: {image: $img},
    variables: {POSTGRES_USER: "tfstate", POSTGRES_DB: "tfstate", POSTGRES_PASSWORD: $pw,
                PGDATA: "/var/lib/postgresql/data/pgdata"}}}')
  # shellcheck disable=SC2016 # $ tokens are GraphQL variables
  service_id=$(railway_gql 'mutation ServiceCreate($input: ServiceCreateInput!) { serviceCreate(input: $input) { id } }' "$vars" | jq -r '.serviceCreate.id')
  unset password vars
  note "postgres service created"
fi

# 3. Volume
# shellcheck disable=SC2016 # $ tokens are GraphQL variables
volumes=$(railway_gql 'query ProjectVolumes($id: String!) { project(id: $id) { volumes { edges { node { id volumeInstances { edges { node { serviceId environmentId } } } } } } } }' \
  "$(jq -cn --arg id "$project_id" '{id: $id}')")
has_volume=$(jq --arg s "$service_id" --arg e "$env_id" '[.project.volumes.edges[].node.volumeInstances.edges[].node | select(.serviceId == $s and .environmentId == $e)] | length' <<<"$volumes")
if [[ $has_volume == 0 ]]; then
  ((print_only)) && absent "volume"
  # shellcheck disable=SC2016 # $ tokens are GraphQL variables
  railway_gql 'mutation VolumeCreate($input: VolumeCreateInput!) { volumeCreate(input: $input) { id } }' \
    "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{input: {projectId: $p, environmentId: $e, serviceId: $s, mountPath: "/var/lib/postgresql/data"}}')" >/dev/null
  note "volume created"
fi

# 4. TCP proxy
ids=$(jq -cn --arg e "$env_id" --arg s "$service_id" '{e: $e, s: $s}')
# shellcheck disable=SC2016 # $ tokens are GraphQL variables
proxy=$(railway_gql 'query TcpProxies($e: String!, $s: String!) { tcpProxies(environmentId: $e, serviceId: $s) { id domain proxyPort applicationPort } }' "$ids" | jq -c '.tcpProxies[0] // empty')
if [[ -z $proxy ]]; then
  ((print_only)) && absent "TCP proxy"
  # shellcheck disable=SC2016 # $ tokens are GraphQL variables
  proxy=$(railway_gql 'mutation TcpProxyCreate($input: TCPProxyCreateInput!) { tcpProxyCreate(input: $input) { id domain proxyPort applicationPort } }' \
    "$(jq -cn --arg e "$env_id" --arg s "$service_id" '{input: {environmentId: $e, serviceId: $s, applicationPort: 5432}}')" | jq -c '.tcpProxyCreate')
  note "TCP proxy created"
fi
host=$(jq -r '.domain' <<<"$proxy")
port=$(jq -r '.proxyPort' <<<"$proxy")

# 5. Initial deployment
# shellcheck disable=SC2016 # $ tokens are GraphQL variables
deployed=$(railway_gql 'query Deployments($input: DeploymentListInput!) { deployments(input: $input, first: 1) { edges { node { id status } } } }' \
  "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{input: {projectId: $p, environmentId: $e, serviceId: $s}}')" | jq '.deployments.edges | length')
if [[ $deployed == 0 ]]; then
  ((print_only)) && absent "database never deployed"
  # shellcheck disable=SC2016 # $ tokens are GraphQL variables
  railway_gql 'mutation ServiceInstanceDeployV2($e: String!, $s: String!) { serviceInstanceDeployV2(environmentId: $e, serviceId: $s) }' "$ids" >/dev/null
  note "initial deployment triggered"
fi

# 6. Read password back from service variables
# shellcheck disable=SC2016 # $ tokens are GraphQL variables
password=$(railway_gql 'query Variables($p: String!, $e: String!, $s: String!) { variables(projectId: $p, environmentId: $e, serviceId: $s) }' \
  "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{p: $p, e: $e, s: $s}')" | jq -r '.variables.POSTGRES_PASSWORD // empty')
[[ -n $password ]] || { echo "create-tfstate-db: POSTGRES_PASSWORD not found on postgres service" >&2; exit 4; }
conn="postgres://tfstate:${password}@${host}:${port}/tfstate?sslmode=require"

if ((in_actions)); then
  echo "::add-mask::$password"
  echo "::add-mask::$conn"
fi
for m in ${messages[@]+"${messages[@]}"}; do echo "create-tfstate-db: $m" >&2; done

# Something was created or deployed in this run: the database may still be starting.
wait_needed=0
if ((${#messages[@]})) || [[ ${TFSTATE_WAIT:-0} == 1 ]]; then wait_needed=1; fi
if [[ ${TFSTATE_SKIP_WAIT:-0} != 1 && $print_only == 0 && $wait_needed == 1 ]]; then
  psql_bin=${TFSTATE_PSQL:-psql}
  docker_bin=${TFSTATE_DOCKER:-docker}
  # Same multi-arch index (linux/amd64, linux/arm64) as web/scripts/test-migrations.sh.
  client_image=${TFSTATE_CLIENT_IMAGE:-postgres:17-alpine@sha256:cc4e2396139bef278ab10859a6c70354cdf388d845381a01ca0aadce12f104c0}
  # Exported by the shell itself (not through `env NAME=value`, whose own arguments would show).
  export PGHOST=$host PGPORT=$port PGUSER=tfstate PGPASSWORD=$password PGDATABASE=tfstate \
    PGSSLMODE=require PGCONNECT_TIMEOUT=10
  if command -v "$psql_bin" >/dev/null 2>&1; then
    probe() { "$psql_bin" -tAc 'select 1'; }
  elif command -v "$docker_bin" >/dev/null 2>&1; then
    echo "create-tfstate-db: $psql_bin not found, waiting through a postgres client container" >&2
    probe() {
      "$docker_bin" run --rm -e PGHOST -e PGPORT -e PGUSER -e PGPASSWORD \
        -e PGDATABASE -e PGSSLMODE -e PGCONNECT_TIMEOUT --entrypoint psql "$client_image" -tAc 'select 1'
    }
  else
    echo "create-tfstate-db: $psql_bin not found: it is needed to wait for the newly created state database (install postgresql-client or docker on the runner, or point TFSTATE_PSQL at a psql binary)" >&2
    exit 6
  fi
  wait_seconds=${TFSTATE_WAIT_SECONDS:-300}
  deadline=$(($(date +%s) + wait_seconds))
  last_error=''
  until last_error=$(probe 2>&1 >/dev/null); do
    if (($(date +%s) > deadline)); then
      echo "create-tfstate-db: database did not respond to 'select 1' after $wait_seconds seconds" >&2
      [[ -z $last_error ]] || printf 'create-tfstate-db: last error: %s\n' "$(tail -n 3 <<<"$last_error")" >&2
      exit 5
    fi
    sleep "${TFSTATE_WAIT_INTERVAL:-10}"
  done
  unset PGHOST PGPORT PGUSER PGPASSWORD PGDATABASE PGSSLMODE PGCONNECT_TIMEOUT
fi

if ((in_actions)); then
  printf 'PG_CONN_STR=%s\n' "$conn" >>"$GITHUB_ENV"
  echo "create-tfstate-db: PG_CONN_STR written to GITHUB_ENV" >&2
elif ((print)); then
  printf 'PG_CONN_STR=%s\n' "$conn"
else
  echo "create-tfstate-db: state database ready (--print to show connection string)" >&2
fi
