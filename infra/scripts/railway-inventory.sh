#!/usr/bin/env bash
# railway-inventory.sh [--print-query]
#
# Read-only inventory of the Railway workspace: sends ONE GraphQL query and prints, per project,
# its id, creation date, environments, services (source, Railway and custom domains with the DNS
# target Railway asks for, latest deployment) and volumes. The tables are Markdown, so they read
# in a terminal and render in $GITHUB_STEP_SUMMARY (appended when that variable is set).
#
#   --print-query  print the GraphQL query and exit (no network call); used by the dry run.
#
# Safety, by construction: the query has no `variables`, `meta`, `config` or token field, so no
# secret value can come back; it is a `query`, never a `mutation`; the token only travels in the
# request header written by railway_gql (railway-gql.sh), which never logs it. On an API error the
# error message is printed and the script exits non-zero.
#
# Inputs: RAILWAY_API_TOKEN (required), RAILWAY_WORKSPACE_ID (default "Git Facet" workspace),
#         RAILWAY_GRAPHQL_ENDPOINT.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"

# shellcheck disable=SC2016 # $ws is a GraphQL variable
query='query Inventory($ws: String!) { projects(workspaceId: $ws, first: 100) {
  pageInfo { hasNextPage }
  edges { node { id name createdAt
    services { edges { node { id name createdAt } } }
    volumes { edges { node { id name createdAt } } }
    environments { edges { node { id name createdAt
      serviceInstances { edges { node { serviceId serviceName
        source { image repo }
        domains {
          serviceDomains { domain }
          customDomains { domain status { verified certificateStatus
            dnsRecords { fqdn recordType requiredValue currentValue status } } }
        }
        latestDeployment { status createdAt }
      } } }
      volumeInstances { edges { node { volumeId serviceId mountPath } } }
    } } }
  } }
} }'

case ${1:-} in
  --print-query) printf '%s\n' "$query"; exit 0 ;;
  '') ;;
  *) echo "usage: railway-inventory.sh [--print-query]" >&2; exit 64 ;;
esac

workspace=${RAILWAY_WORKSPACE_ID:-0bd3c23c-5f19-401e-9671-801c378e8e30}
data=$(railway_gql "$query" "$(jq -cn --arg ws "$workspace" '{ws: $ws}')") || {
  echo "railway-inventory: query failed (see the message above)" >&2
  exit 1
}

report=$(jq -r --arg ws "$workspace" '
  def cell: tostring | gsub("\\|"; "\\|") | gsub("\n"; " ");
  def day: if . == null then "-" else .[0:16] | sub("T"; " ") end;
  def list(f): [.[] | f] | if length == 0 then "-" else join("<br>") end;
  def nodes: (.edges // []) | map(.node);
  "# Railway inventory, workspace \($ws)",
  "",
  "\(.projects.edges | length) project(s)\(if .projects.pageInfo.hasNextPage then " (MORE NOT SHOWN: first 100 only)" else "" end).",
  (.projects | nodes | sort_by(.name)[] as $p
   | ($p.environments | nodes) as $envs
   | ($envs | map({key: .id, value: .name}) | from_entries) as $envname
   | ($p.services | nodes | map({key: .id, value: .name}) | from_entries) as $svcname
   | ([$envs[] | (.serviceInstances | nodes)[] | .serviceId] | unique) as $deployed
   | "",
     "## Project `\($p.name)`",
     "",
     "- id: `\($p.id)`, created \($p.createdAt | day)",
     "- environments: \([$envs[] | "`\(.name)` (`\(.id)`)"] | if length == 0 then "none" else join(", ") end)",
     "- services: \([$p.services | nodes | .[] | "`\(.name)` (`\(.id)`)"] | if length == 0 then "none" else join(", ") end)",
     ([$p.services | nodes | .[] | select(.id as $i | $deployed | index($i) | not) | "`\(.name)`"]
      | if length > 0 then "- services with no instance in any environment: \(join(", "))" else empty end),
     "",
     "| Environment | Service | Source | Railway domains | Custom domains (DNS record Railway asks for; verified; certificate) | Latest deployment |",
     "|---|---|---|---|---|---|",
     ($envs[] as $e | ($e.serviceInstances | nodes)[]
      | "| \($e.name | cell) | \(.serviceName | cell) | \(
          if .source.image then "image `\(.source.image)`"
          elif .source.repo then "repo `\(.source.repo)`" else "none" end | cell) | \(
          .domains.serviceDomains // [] | list("`\(.domain)`") | cell) | \(
          .domains.customDomains // [] | list(
            "`\(.domain)`: \((.status.dnsRecords // []) | map("\(.recordType // "?") \(.fqdn // "?") -> `\(.requiredValue // "?")` (now `\(.currentValue // "-")`, \(.status // "?"))") | join("; ")); verified \(.status.verified // "?"); cert \(.status.certificateStatus // "?")") | cell) | \(
          if .latestDeployment then "\(.latestDeployment.status) \(.latestDeployment.createdAt | day)" else "none" end | cell) |"),
     "",
     "Volumes: \(
       [$p.volumes | nodes | .[] | .id as $vid
        | "`\(.name)` (`\(.id)`, created \(.createdAt | day))\(
            [$envs[] as $e | ($e.volumeInstances | nodes)[] | select(.volumeId == $vid)
             | " \($e.name): \($svcname[.serviceId // ""] // "unattached") at `\(.mountPath // "?")`"] | join(";"))"]
       | if length == 0 then "none" else join("; ") end)")
' <<<"$data")

printf '%s\n' "$report"
if [[ -n ${GITHUB_STEP_SUMMARY:-} ]]; then
  printf '%s\n' "$report" >>"$GITHUB_STEP_SUMMARY"
fi
