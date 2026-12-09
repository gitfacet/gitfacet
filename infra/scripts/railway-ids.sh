#!/usr/bin/env bash
# railway-ids.sh <projet> <environnement> <service>
# Retrouve par nom exact, dans l'espace de travail, les identifiants Railway et affiche :
#   RAILWAY_PROJECT_ID=…  RAILWAY_ENVIRONMENT_ID=…  RAILWAY_SERVICE_ID=…
# Sous GitHub Actions, les ajoute aussi à $GITHUB_ENV. Code 4 si un nom est introuvable ou en double.
# Entrées : RAILWAY_API_TOKEN, RAILWAY_WORKSPACE_ID (défaut espace « Git Facet »).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"

if (($# != 3)); then
  echo "usage : railway-ids.sh <projet> <environnement> <service>" >&2
  exit 64
fi
project_name=$1 env_name=$2 service_name=$3
workspace=${RAILWAY_WORKSPACE_ID:-0bd3c23c-5f19-401e-9671-801c378e8e30}

# shellcheck disable=SC2016 # les $ sont des variables GraphQL
data=$(railway_gql 'query Projects($ws: String!) { projects(workspaceId: $ws) { edges { node { id name environments { edges { node { id name } } } services { edges { node { id name } } } } } } }' \
  "$(jq -cn --arg ws "$workspace" '{ws: $ws}')")

pick() { # <json tableau de {id,name}> <nom> <genre>
  local n
  n=$(jq --arg n "$2" '[.[] | select(.name == $n)] | length' <<<"$1")
  if [[ $n != 1 ]]; then
    echo "railway-ids : $3 « $2 » $([[ $n == 0 ]] && echo introuvable || echo "en $n exemplaires")" >&2
    exit 4
  fi
  jq -r --arg n "$2" '.[] | select(.name == $n) | .id' <<<"$1"
}

project_id=$(pick "$(jq -c '[.projects.edges[].node | {id, name}]' <<<"$data")" "$project_name" projet)
project=$(jq -c --arg id "$project_id" '.projects.edges[].node | select(.id == $id)' <<<"$data")
env_id=$(pick "$(jq -c '[.environments.edges[].node]' <<<"$project")" "$env_name" environnement)
service_id=$(pick "$(jq -c '[.services.edges[].node]' <<<"$project")" "$service_name" service)

out=$(printf 'RAILWAY_PROJECT_ID=%s\nRAILWAY_ENVIRONMENT_ID=%s\nRAILWAY_SERVICE_ID=%s\n' "$project_id" "$env_id" "$service_id")
printf '%s\n' "$out"
if [[ -n ${GITHUB_ENV:-} ]]; then
  printf '%s\n' "$out" >>"$GITHUB_ENV"
fi
