#!/usr/bin/env bash
# create-tfstate-db.sh [--print-only] [--print]
#
# Base Postgres qui garde l'état OpenTofu (projet Railway `gitfacet-tfstate`). Chaque étape
# « cherche, sinon crée » : deux exécutions successives donnent la même adresse, et la seconde
# n'envoie aucune mutation.
#
#   (défaut)      mode « ensure » : crée ce qui manque
#   --print-only  ne crée rien ; code 3 si la base n'existe pas (plans sur demande de fusion)
#   --print       hors GitHub Actions, affiche la ligne PG_CONN_STR=… (sinon rien)
#
# Entrées : RAILWAY_API_TOKEN (obligatoire), RAILWAY_WORKSPACE_ID, TFSTATE_PROJECT_NAME,
#           RAILWAY_GRAPHQL_ENDPOINT, TFSTATE_SKIP_WAIT=1 (ne pas attendre la base).
# Sous GitHub Actions : masque le mot de passe et l'adresse avant toute autre sortie, puis
# écrit PG_CONN_STR dans $GITHUB_ENV.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/../scripts/railway-gql.sh"

print_only=0 print=0
for arg in "$@"; do
  case $arg in
    --print-only) print_only=1 ;;
    --print) print=1 ;;
    *) echo "usage : create-tfstate-db.sh [--print-only] [--print]" >&2; exit 64 ;;
  esac
done

workspace=${RAILWAY_WORKSPACE_ID:-0bd3c23c-5f19-401e-9671-801c378e8e30}
project_name=${TFSTATE_PROJECT_NAME:-gitfacet-tfstate}
image=${TFSTATE_POSTGRES_IMAGE:-ghcr.io/railwayapp-templates/postgres-ssl:17}
in_actions=0
if [[ -n ${GITHUB_ACTIONS:-} ]]; then in_actions=1; fi

# Les messages de progression sont retenus jusqu'à ce que le mot de passe soit masqué.
messages=()
note() { messages+=("$*"); }
absent() {
  echo "base d'état absente : lancer le script sans --print-only ($*)" >&2
  exit 3
}

# 1. Projet
# shellcheck disable=SC2016 # les $ sont des variables GraphQL
data=$(railway_gql 'query Projects($ws: String!) { projects(workspaceId: $ws) { edges { node { id name environments { edges { node { id name } } } services { edges { node { id name } } } } } } }' \
  "$(jq -cn --arg ws "$workspace" '{ws: $ws}')")
project=$(jq -c --arg n "$project_name" '[.projects.edges[].node | select(.name == $n)]' <<<"$data")
case $(jq length <<<"$project") in
  0)
    ((print_only)) && absent "projet $project_name"
    # shellcheck disable=SC2016 # les $ sont des variables GraphQL
    created=$(railway_gql 'mutation ProjectCreate($input: ProjectCreateInput!) { projectCreate(input: $input) { id name environments { edges { node { id name } } } services { edges { node { id name } } } } }' \
      "$(jq -cn --arg n "$project_name" --arg ws "$workspace" '{input: {name: $n, workspaceId: $ws, defaultEnvironmentName: "production", isPublic: false}}')")
    project=$(jq -c '.projectCreate' <<<"$created")
    note "projet $project_name créé"
    ;;
  1) project=$(jq -c '.[0]' <<<"$project") ;;
  *) echo "create-tfstate-db : plusieurs projets nommés $project_name" >&2; exit 4 ;;
esac
project_id=$(jq -r '.id' <<<"$project")
env_id=$(jq -r '[.environments.edges[].node | select(.name == "production")][0].id // empty' <<<"$project")
[[ -n $env_id ]] || { echo "create-tfstate-db : environnement production introuvable" >&2; exit 4; }

# 2. Service postgres (mot de passe généré seulement à la création)
service_id=$(jq -r '[.services.edges[].node | select(.name == "postgres")][0].id // empty' <<<"$project")
if [[ -z $service_id ]]; then
  ((print_only)) && absent "service postgres"
  password=$(openssl rand -hex 24)
  if ((in_actions)); then echo "::add-mask::$password"; fi
  vars=$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg img "$image" --arg pw "$password" '{input: {
    projectId: $p, environmentId: $e, name: "postgres", source: {image: $img},
    variables: {POSTGRES_USER: "tfstate", POSTGRES_DB: "tfstate", POSTGRES_PASSWORD: $pw,
                PGDATA: "/var/lib/postgresql/data/pgdata"}}}')
  # shellcheck disable=SC2016 # les $ sont des variables GraphQL
  service_id=$(railway_gql 'mutation ServiceCreate($input: ServiceCreateInput!) { serviceCreate(input: $input) { id } }' "$vars" | jq -r '.serviceCreate.id')
  unset password vars
  note "service postgres créé"
fi

# 3. Volume
# shellcheck disable=SC2016 # les $ sont des variables GraphQL
volumes=$(railway_gql 'query ProjectVolumes($id: String!) { project(id: $id) { volumes { edges { node { id volumeInstances { edges { node { serviceId environmentId } } } } } } } }' \
  "$(jq -cn --arg id "$project_id" '{id: $id}')")
has_volume=$(jq --arg s "$service_id" --arg e "$env_id" '[.project.volumes.edges[].node.volumeInstances.edges[].node | select(.serviceId == $s and .environmentId == $e)] | length' <<<"$volumes")
if [[ $has_volume == 0 ]]; then
  ((print_only)) && absent "volume"
  # shellcheck disable=SC2016 # les $ sont des variables GraphQL
  railway_gql 'mutation VolumeCreate($input: VolumeCreateInput!) { volumeCreate(input: $input) { id } }' \
    "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{input: {projectId: $p, environmentId: $e, serviceId: $s, mountPath: "/var/lib/postgresql/data"}}')" >/dev/null
  note "volume créé"
fi

# 4. Accès réseau TCP
ids=$(jq -cn --arg e "$env_id" --arg s "$service_id" '{e: $e, s: $s}')
# shellcheck disable=SC2016 # les $ sont des variables GraphQL
proxy=$(railway_gql 'query TcpProxies($e: String!, $s: String!) { tcpProxies(environmentId: $e, serviceId: $s) { id domain proxyPort applicationPort } }' "$ids" | jq -c '.tcpProxies[0] // empty')
if [[ -z $proxy ]]; then
  ((print_only)) && absent "accès réseau"
  # shellcheck disable=SC2016 # les $ sont des variables GraphQL
  proxy=$(railway_gql 'mutation TcpProxyCreate($input: TCPProxyCreateInput!) { tcpProxyCreate(input: $input) { id domain proxyPort applicationPort } }' \
    "$(jq -cn --arg e "$env_id" --arg s "$service_id" '{input: {environmentId: $e, serviceId: $s, applicationPort: 5432}}')" | jq -c '.tcpProxyCreate')
  note "accès réseau créé"
fi
host=$(jq -r '.domain' <<<"$proxy")
port=$(jq -r '.proxyPort' <<<"$proxy")

# 5. Premier déploiement
# shellcheck disable=SC2016 # les $ sont des variables GraphQL
deployed=$(railway_gql 'query Deployments($input: DeploymentListInput!) { deployments(input: $input, first: 1) { edges { node { id status } } } }' \
  "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{input: {projectId: $p, environmentId: $e, serviceId: $s}}')" | jq '.deployments.edges | length')
if [[ $deployed == 0 ]]; then
  ((print_only)) && absent "base jamais déployée"
  # shellcheck disable=SC2016 # les $ sont des variables GraphQL
  railway_gql 'mutation ServiceInstanceDeployV2($e: String!, $s: String!) { serviceInstanceDeployV2(environmentId: $e, serviceId: $s) }' "$ids" >/dev/null
  note "premier déploiement lancé"
fi

# 6. Mot de passe relu dans les variables du service
# shellcheck disable=SC2016 # les $ sont des variables GraphQL
password=$(railway_gql 'query Variables($p: String!, $e: String!, $s: String!) { variables(projectId: $p, environmentId: $e, serviceId: $s) }' \
  "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{p: $p, e: $e, s: $s}')" | jq -r '.variables.POSTGRES_PASSWORD // empty')
[[ -n $password ]] || { echo "create-tfstate-db : POSTGRES_PASSWORD introuvable sur le service postgres" >&2; exit 4; }
conn="postgres://tfstate:${password}@${host}:${port}/tfstate?sslmode=require"

if ((in_actions)); then
  echo "::add-mask::$password"
  echo "::add-mask::$conn"
fi
for m in ${messages[@]+"${messages[@]}"}; do echo "create-tfstate-db : $m" >&2; done

if [[ ${TFSTATE_SKIP_WAIT:-0} != 1 && $print_only == 0 ]]; then
  deadline=$(($(date +%s) + 300))
  until psql "$conn" -tAc 'select 1' >/dev/null 2>&1; do
    if (($(date +%s) > deadline)); then
      echo "create-tfstate-db : la base ne répond pas à « select 1 » après 5 minutes" >&2
      exit 5
    fi
    sleep 10
  done
fi

if ((in_actions)); then
  printf 'PG_CONN_STR=%s\n' "$conn" >>"$GITHUB_ENV"
  echo "create-tfstate-db : PG_CONN_STR écrite dans GITHUB_ENV" >&2
elif ((print)); then
  printf 'PG_CONN_STR=%s\n' "$conn"
else
  echo "create-tfstate-db : base d'état prête (--print pour afficher l'adresse)" >&2
fi
