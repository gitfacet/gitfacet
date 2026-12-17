#!/usr/bin/env bash
# Read-only report of Railway native Postgres volume backup configuration.
# shellcheck shell=bash
# shellcheck disable=SC1091,SC2016
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"

project_name=${RAILWAY_PROJECT_NAME:-}
environment_name=${RAILWAY_ENVIRONMENT_NAME:-}
service_name=${RAILWAY_SERVICE_NAME:-postgres}
while (($#)); do
  case $1 in
    --project) (($# >= 2)) || { echo 'usage: railway-pg-backup-status.sh --project NAME --environment NAME' >&2; exit 64; }; project_name=$2; shift 2 ;;
    --environment) (($# >= 2)) || { echo 'usage: railway-pg-backup-status.sh --project NAME --environment NAME' >&2; exit 64; }; environment_name=$2; shift 2 ;;
    --service) (($# >= 2)) || { echo 'usage: railway-pg-backup-status.sh --project NAME --environment NAME [--service NAME]' >&2; exit 64; }; service_name=$2; shift 2 ;;
    -h|--help) echo 'usage: railway-pg-backup-status.sh --project NAME --environment NAME [--service postgres]'; exit 0 ;;
    *) echo "railway-pg-backup-status.sh: unknown option: $1" >&2; exit 64 ;;
  esac
done
[[ -n $project_name && -n $environment_name ]] || { echo 'railway-pg-backup-status.sh: project and environment are required' >&2; exit 64; }

workspace=${RAILWAY_WORKSPACE_ID:-0bd3c23c-5f19-401e-9671-801c378e8e30}
project_vars=$(jq -cn --arg ws "$workspace" '{ws: $ws}')
projects=$(railway_gql 'query Projects($ws: String!) { projects(workspaceId: $ws) { edges { node { id name environments { edges { node { id name } } } services { edges { node { id name } } } } } } }' "$project_vars")
project=$(jq -c --arg name "$project_name" '[.projects.edges[].node | select(.name == $name)] | if length == 1 then .[0] else empty end' <<<"$projects")
[[ -n $project ]] || { echo "railway-pg-backup-status.sh: project '$project_name' was not found or is not unique" >&2; exit 4; }
project_id=$(jq -r '.id' <<<"$project")
environment_id=$(jq -r --arg name "$environment_name" '.environments.edges[].node | select(.name == $name) | .id' <<<"$project")
service_id=$(jq -r --arg name "$service_name" '.services.edges[].node | select(.name == $name) | .id' <<<"$project")
[[ -n $environment_id && $environment_id != null ]] || { echo "railway-pg-backup-status.sh: environment '$environment_name' was not found" >&2; exit 4; }
[[ -n $service_id && $service_id != null ]] || { echo "railway-pg-backup-status.sh: service '$service_name' was not found" >&2; exit 4; }

# Railway exposes backup schedules per attached volume instance via
# volumeInstanceBackupScheduleList rather than on the Volume type. The dashboard remains
# authoritative because Railway does not expose a mutation to enable native backups.
volume_vars=$(jq -cn --arg project "$project_id" '{project: $project}')
data=$(railway_gql 'query PostgresVolumes($project: String!) { project(id: $project) { volumes { edges { node { id name } } } environments { edges { node { id name volumeInstances { edges { node { id volumeId serviceId mountPath } } } } } } } }' "$volume_vars") || {
  echo "Automated Railway volume backup status could not be read for $project_name/$environment_name." >&2
  echo "Open Railway Dashboard → $project_name → $environment_name → $service_name → Volumes → postgres-volume → Backups and enable automated backups." >&2
  exit 1
}
volume_instance=$(jq -c --arg env "$environment_id" --arg svc "$service_id" '[.project.environments.edges[]?.node | select(.id == $env) | .volumeInstances.edges[]?.node | select(.serviceId == $svc)][0] // empty' <<<"$data")
volume_instance_id=''
volume_id=''
if [[ -n $volume_instance ]]; then
  volume_instance_id=$(jq -r '.id // empty' <<<"$volume_instance")
  volume_id=$(jq -r '.volumeId // empty' <<<"$volume_instance")
fi
volume=$(jq -c --arg id "$volume_id" '.project.volumes.edges[]?.node | select(.id == $id)' <<<"$data")
if [[ -z $volume ]]; then
  echo "No Postgres volume is attached to $service_name in $project_name/$environment_name." >&2
  echo "Open Railway Dashboard → $project_name → $environment_name → $service_name → Volumes → postgres-volume → Backups and enable automated backups." >&2
  exit 1
fi
if [[ -z $volume_instance_id ]]; then
  echo "Automated Railway volume backup status could not be read for $project_name/$environment_name (missing volume instance ID)." >&2
  echo "Open Railway Dashboard → $project_name → $environment_name → $service_name → Volumes → postgres-volume → Backups and enable automated backups." >&2
  exit 1
fi
schedule_vars=$(jq -cn --arg id "$volume_instance_id" '{id: $id}')
schedule_data=$(railway_gql 'query VolumeBackupSchedule($id: String!) { volumeInstanceBackupScheduleList(volumeInstanceId: $id) { id kind cron } }' "$schedule_vars") || {
  echo "Automated Railway volume backup status could not be read for $project_name/$environment_name." >&2
  echo "Open Railway Dashboard → $project_name → $environment_name → $service_name → Volumes → postgres-volume → Backups and enable automated backups." >&2
  exit 1
}
schedules=$(jq -c '(.volumeInstanceBackupScheduleList // [])' <<<"$schedule_data")
if (($(jq -r 'length' <<<"$schedules") == 0)); then
  echo "Automated Railway volume backups are not enabled for $project_name/$environment_name." >&2
  echo "Open Railway Dashboard → $project_name → $environment_name → $service_name → Volumes → postgres-volume → Backups and enable automated backups." >&2
  exit 1
fi
schedule=$(jq -r 'map("\(.kind // "UNKNOWN") (\(.cron // "-"))") | join(", ")' <<<"$schedules")
printf 'Railway Postgres volume backup status\nproject: %s\nenvironment: %s\nservice: %s\nvolume: %s\nschedule: %s\n' \
  "$project_name" "$environment_name" "$service_name" "$(jq -r '.name' <<<"$volume")" "$schedule"
