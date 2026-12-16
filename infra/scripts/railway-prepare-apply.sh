#!/usr/bin/env bash
# Prepare Railway resources left behind by a partial OpenTofu apply, then bootstrap web.
# railway-prepare-apply.sh <tofu root dir> <gateway image> <web image> [gateway_cache volume name]
set -euo pipefail

dir=${1:?usage: railway-prepare-apply.sh <tofu root dir> <gateway image> <web image> [gateway_cache volume name]}
gw_image=${2:?usage: railway-prepare-apply.sh <tofu root dir> <gateway image> <web image> [gateway_cache volume name]}
web_image=${3:?usage: railway-prepare-apply.sh <tofu root dir> <gateway image> <web image> [gateway_cache volume name]}
volume_name=${4:-git-acl-cache}
if [[ ! $volume_name =~ ^[a-z0-9][a-z0-9-]{0,62}$ || $volume_name == postgres-volume ]]; then
  echo "railway-prepare-apply: invalid gateway_cache volume name: $volume_name" >&2
  exit 2
fi
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"

tofu_bin=${TOFU:-tofu}
state_err=$(mktemp)
trap 'rm -f "$state_err"' EXIT
if ! state_list=$("$tofu_bin" -chdir="$dir" state list 2>"$state_err"); then
  if grep -Fqi 'No state file was found' "$state_err"; then
    state_list=''
  else
    cat "$state_err" >&2
    exit 1
  fi
fi
has_gateway_cache=false has_web=false has_gateway=false
grep -Fqx 'module.railway.railway_volume.gateway_cache' <<<"$state_list" && has_gateway_cache=true || true
grep -Fqx 'module.railway.railway_service.web' <<<"$state_list" && has_web=true || true
grep -Fqx 'module.railway.railway_service.gateway' <<<"$state_list" && has_gateway=true || true

# A complete state needs no API calls and no preparatory apply.
if [[ $has_gateway_cache == true && $has_web == true && $has_gateway == true ]]; then
  exit 0
fi

project_id=''
if [[ -n $state_list ]]; then
  project_json=$("$tofu_bin" -chdir="$dir" show -json)
  project_id=$(jq -r '[.values.root_module.resources[]? | select(.type == "railway_project") | .values.id][0] // empty' <<<"$project_json")
  if [[ -z $project_id ]]; then
    project_id=$("$tofu_bin" -chdir="$dir" output -raw project_id 2>/dev/null || true)
  fi
fi

# A fresh state has no project yet. The normal apply below creates it.
if [[ -n $project_id ]]; then
  # shellcheck disable=SC2016
  orphans_query='query ProjectOrphans($projectId: String!) { project(id: $projectId) { id services { edges { node { id name } } } volumes { edges { node { id name } } } environments { edges { node { id serviceInstances { edges { node { serviceId } } } volumeInstances { edges { node { volumeId serviceId } } } } } } } }'
  project_vars=$(jq -cn --arg projectId "$project_id" '{projectId: $projectId}')
  project_data=$(railway_gql "$orphans_query" "$project_vars")

  validate_project_data() {
    jq -e '
      (.project | type == "object")
      and (.project.services.edges | type == "array")
      and (.project.volumes.edges | type == "array")
      and (.project.environments.edges | type == "array" and length > 0)
      and (all(.project.environments.edges[];
        (.node.serviceInstances.edges | type == "array")
        and (.node.volumeInstances.edges | type == "array")))
    ' <<<"$1" >/dev/null 2>&1
  }
  if ! validate_project_data "$project_data"; then
    echo "railway-prepare-apply: unexpected Railway ProjectOrphans response shape; refusing to delete resources" >&2
    exit 1
  fi

  poll_removed() {
    local kind=$1 id=$2 attempt=1 latest found
    local attempts=${RAILWAY_ORPHAN_POLL_ATTEMPTS:-10}
    local interval=${RAILWAY_ORPHAN_POLL_INTERVAL_SECONDS:-2}
    while ((attempt <= attempts)); do
      latest=$(railway_gql "$orphans_query" "$project_vars") || return 1
      if ! validate_project_data "$latest"; then
        echo "railway-prepare-apply: unexpected Railway ProjectOrphans poll response shape" >&2
        return 1
      fi
      if [[ $kind == volume ]]; then
        found=$(jq -r --arg id "$id" '[.project.volumes.edges[].node | select(.id == $id)] | length' <<<"$latest")
      else
        found=$(jq -r --arg id "$id" '[.project.services.edges[].node | select(.id == $id)] | length' <<<"$latest")
      fi
      [[ $found == 0 ]] && return 0
      ((attempt == attempts)) || sleep "$interval"
      attempt=$((attempt + 1))
    done
    echo "railway-prepare-apply: $kind $id was not removed after $attempts polls" >&2
    return 1
  }

  if [[ $has_gateway_cache == false ]]; then
    while IFS=$'\t' read -r volume_id current_volume_name; do
      [[ -n $volume_id ]] || continue
      [[ $current_volume_name == "$volume_name" ]] || continue
      attached_count=$(jq -r --arg id "$volume_id" '[.project.environments.edges[].node.volumeInstances.edges[].node | select(.volumeId == $id and (.serviceId // "") != "")] | length' <<<"$project_data")
      if [[ $attached_count == 0 ]]; then
        # shellcheck disable=SC2016 # GraphQL variables are supplied in the JSON argument
        delete_resp=$(railway_gql 'mutation VolumeDelete($volumeId: String!) { volumeDelete(volumeId: $volumeId) }' \
          "$(jq -cn --arg volumeId "$volume_id" '{volumeId: $volumeId}')")
        if ! jq -e '.volumeDelete == true' <<<"$delete_resp" >/dev/null 2>&1; then
          echo "railway-prepare-apply: volumeDelete failed for $volume_id ($current_volume_name): $delete_resp" >&2
          exit 1
        fi
        poll_removed volume "$volume_id"
      fi
    done < <(jq -r '.project.volumes.edges[].node | [.id, .name] | @tsv' <<<"$project_data")
  fi

  for service_name in web gateway; do
    [[ $service_name == web && $has_web == true ]] && continue
    [[ $service_name == gateway && $has_gateway == true ]] && continue
    while IFS=$'\t' read -r service_id current_name; do
      [[ -n $service_id && $current_name == "$service_name" ]] || continue
      instance_count=$(jq -r --arg id "$service_id" '[.project.environments.edges[].node.serviceInstances.edges[].node | select(.serviceId == $id)] | length' <<<"$project_data")
      if [[ $instance_count == 0 ]]; then
        # shellcheck disable=SC2016 # GraphQL variables are supplied in the JSON argument
        delete_resp=$(railway_gql 'mutation ServiceDelete($id: String!) { serviceDelete(id: $id) }' \
          "$(jq -cn --arg id "$service_id" '{id: $id}')")
        if ! jq -e '.serviceDelete == true' <<<"$delete_resp" >/dev/null 2>&1; then
          echo "railway-prepare-apply: serviceDelete failed for $service_id ($current_name): $delete_resp" >&2
          exit 1
        fi
        poll_removed service "$service_id"
      fi
    done < <(jq -r '.project.services.edges[].node | [.id, .name] | @tsv' <<<"$project_data")
  done
fi

if [[ $has_web == false ]]; then
  "$tofu_bin" -chdir="$dir" apply -auto-approve -lock-timeout=10m -no-color \
    -var "gateway_image=$gw_image" -var "web_image=$web_image" -var 'web_cdn_enabled=false'
fi
