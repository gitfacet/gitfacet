#!/usr/bin/env bash
# railway-domain-status.sh <project> <environment> <service> <domain> [--wait <seconds>]
# Prints, for each DNS record requested by Railway: name, type (recordType), expected value,
# current value, status; then domain verification status and certificate status.
# With --wait: polls every 30 s until verified and certificate is valid, otherwise exits 5.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=infra/scripts/railway-gql.sh
source "$here/railway-gql.sh"

if (($# != 4 && $# != 6)) || { (($# == 6)) && [[ $5 != --wait ]]; }; then
  echo "usage: railway-domain-status.sh <project> <environment> <service> <domain> [--wait <seconds>]" >&2
  exit 64
fi
domain=$4 wait_s=0
if (($# == 6)); then wait_s=$6; fi
interval=${RAILWAY_DOMAIN_POLL_SECONDS:-30}

ids=$(GITHUB_ENV='' "$here/railway-ids.sh" "$1" "$2" "$3")
project_id=$(sed -n 's/^RAILWAY_PROJECT_ID=//p' <<<"$ids")
env_id=$(sed -n 's/^RAILWAY_ENVIRONMENT_ID=//p' <<<"$ids")
service_id=$(sed -n 's/^RAILWAY_SERVICE_ID=//p' <<<"$ids")

deadline=$(($(date +%s) + wait_s))
while :; do
  # shellcheck disable=SC2016 # $ tokens are GraphQL variables
  data=$(railway_gql 'query Domains($p: String!, $e: String!, $s: String!) { domains(projectId: $p, environmentId: $e, serviceId: $s) { customDomains { id domain status { verified certificateStatus dnsRecords { hostlabel fqdn recordType requiredValue currentValue status } } } } }' \
    "$(jq -cn --arg p "$project_id" --arg e "$env_id" --arg s "$service_id" '{p: $p, e: $e, s: $s}')")
  d=$(jq -c --arg d "$domain" '[.domains.customDomains[] | select(.domain == $d)][0] // empty' <<<"$data")
  if [[ -z $d ]]; then
    echo "railway-domain-status: domain $domain not found on service $3" >&2
    exit 4
  fi
  {
    printf 'NAME\tTYPE\tEXPECTED\tCURRENT\tSTATUS\n'
    jq -r '.status.dnsRecords[] | [(.fqdn // .hostlabel), .recordType, .requiredValue, (.currentValue // "-"), .status] | @tsv' <<<"$d"
  } | column -t -s $'\t'
  verified=$(jq -r '.status.verified' <<<"$d")
  cert=$(jq -r '.status.certificateStatus // "unknown"' <<<"$d")
  echo "verified: $verified; certificate: $cert"
  if [[ $verified == true && $cert =~ VALID$ ]]; then
    exit 0
  fi
  if ((wait_s == 0)); then
    exit 0
  fi
  if (($(date +%s) + interval > deadline)); then
    echo "railway-domain-status: $domain not verified or certificate not valid after ${wait_s}s" >&2
    exit 5
  fi
  sleep "$interval"
done
