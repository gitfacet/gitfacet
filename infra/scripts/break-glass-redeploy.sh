#!/usr/bin/env bash
# break-glass-redeploy.sh: put exact image digests back into service from an operator's machine, when
# the normal path (cd-saas.yml) cannot be used, for example because GitFacet hosts this repository
# and gitfacet.com is down. Needs neither gitfacet.com, git.gitfacet.com nor GitHub: only a local
# clone, Railway, and the registry that Railway pulls the images from (ghcr.io). The first run with
# --method tofu also downloads the OpenTofu providers, which are then kept on the machine.
# Runbook: docs/runbooks/break-glass-redeploy.md.
#
#   break-glass-redeploy.sh [--gateway-image <image>] [--web-image <image>] [options]
#
#   --gateway-image <image>  ghcr.io/gitfacet/gitfacet-gateway-saas[:tag]@sha256:<64 hex>
#   --web-image <image>      ghcr.io/gitfacet/gitfacet-web[:tag]@sha256:<64 hex>
#                            At least one of the two; the other service keeps its current image.
#   --env prod|staging       default prod; staging is for drills
#   --method tofu            (default) same mechanism as rollback-production in cd-saas.yml: OpenTofu,
#                            limited to the two services; the state stays right. Needs the
#                            environment's deployment values (infra/README.md §3).
#   --method railway-api     fallback when those values or the state database are out of reach: only
#                            RAILWAY_API_TOKEN. The state still records the previous images
#                            afterwards: see "After the incident" in the runbook.
#   --dry-run                (default) read, plan and check; change nothing
#   --offline                dry run without network or credentials: checks the arguments, lists the
#                            missing tools and variables (names only) and the steps
#   --execute --confirm <Railway project name>
#                            really redeploy; the name must match --env (gitfacet-saas-prod for prod)
#
# Never prints a secret: OpenTofu's output goes to a private temporary file, only a summary (names and
# images) is shown, and error excerpts have every known secret value and database URL masked.
# With --method tofu, the saved plan is refused unless the image of web and gateway is the only change
# (see plan_problems), and exactly that plan is applied.
#
# Exit codes: 0 done (or dry run accepted), 1 refused or failed, 3 redeployed but the smoke check
# failed, 64 usage.
# Tests: BREAK_GLASS_SMOKE (smoke check command), BREAK_GLASS_POLL_INTERVAL and
# BREAK_GLASS_DEPLOY_TIMEOUT (seconds), TOFU, RAILWAY_GRAPHQL_ENDPOINT.
set -euo pipefail
set +x # an inherited -x would print secrets
umask 077

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../.." && pwd)
tofu_bin=${TOFU:-tofu}

say() { echo "break-glass: $*"; }
die() { echo "break-glass: $*" >&2; exit 1; }
usage() {
  [[ -z ${1:-} ]] || echo "break-glass: $1" >&2
  sed -n 's/^#   \(break-glass-redeploy.sh .*\)/usage: \1/p' "${BASH_SOURCE[0]}" >&2
  echo "  options: --env prod|staging, --method tofu|railway-api, --dry-run (default), --offline, --execute --confirm <project>" >&2
  exit 64
}

# ---------------------------------------------------------------- arguments
gateway_image='' web_image='' env_name=prod method=tofu execute=0 dry_run=0 offline=0 confirm=''
while (($# > 0)); do
  case $1 in
    --gateway-image | --web-image | --env | --method | --confirm)
      (($# >= 2)) || usage "$1 needs a value"
      case $1 in
        --gateway-image) gateway_image=$2 ;;
        --web-image) web_image=$2 ;;
        --env) env_name=$2 ;;
        --method) method=$2 ;;
        --confirm) confirm=$2 ;;
      esac
      shift 2
      ;;
    --execute) execute=1; shift ;;
    --dry-run) dry_run=1; shift ;;
    --offline) offline=1; shift ;;
    -h | --help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) usage "unknown argument: $1" ;;
  esac
done

gateway_re='^ghcr\.io/gitfacet/gitfacet-gateway-saas(:[A-Za-z0-9._-]+)?@sha256:[0-9a-f]{64}$'
web_re='^ghcr\.io/gitfacet/gitfacet-web(:[A-Za-z0-9._-]+)?@sha256:[0-9a-f]{64}$'
[[ -n $gateway_image || -n $web_image ]] || usage "give --gateway-image, --web-image or both"
[[ -z $gateway_image || $gateway_image =~ $gateway_re ]] || usage "--gateway-image is not ghcr.io/gitfacet/gitfacet-gateway-saas@sha256:<64 hex>: $gateway_image"
[[ -z $web_image || $web_image =~ $web_re ]] || usage "--web-image is not ghcr.io/gitfacet/gitfacet-web@sha256:<64 hex>: $web_image"
case $method in tofu | railway-api) ;; *) usage "unknown method: $method" ;; esac
case $env_name in
  prod) project=gitfacet-saas-prod railway_env=production gateway_url=https://git.gitfacet.com issuer=https://gitfacet.com/api/auth ;;
  staging) project=gitfacet-saas railway_env=staging gateway_url=https://git-staging.gitfacet.com issuer=https://staging.gitfacet.com/api/auth ;;
  *) usage "unknown environment: $env_name" ;;
esac
if ((execute)); then
  ((!dry_run && !offline)) || usage "--execute cannot be combined with --dry-run or --offline"
  [[ $confirm == "$project" ]] || usage "--execute needs --confirm $project (the Railway project that will change)"
fi

if ((execute)); then mode=EXECUTE; elif ((offline)); then mode="DRY RUN, OFFLINE (nothing is contacted)"; else mode="DRY RUN (nothing is changed)"; fi
say "$mode"
say "target: $env_name, Railway project $project, environment $railway_env, method $method"
say "web:     ${web_image:-(current image kept)}"
say "gateway: ${gateway_image:-(current image kept)}"

# ---------------------------------------------------------------- tools and credentials (names only)
wanted_tofu=$(sed -n 's/^OPENTOFU_VERSION=//p' "$root/infra/versions.tofu.env")
missing_tools() {
  local t
  for t in jq curl git; do command -v "$t" >/dev/null 2>&1 || printf ' %s' "$t"; done
  if [[ $method == tofu ]]; then
    local have
    have=$("$tofu_bin" version -json 2>/dev/null | jq -r '.terraform_version // empty' 2>/dev/null) || have=''
    [[ $have == "$wanted_tofu" ]] || printf ' tofu=%s(found:%s)' "$wanted_tofu" "${have:-none}"
  fi
}
missing_variables() {
  local v
  [[ -n ${RAILWAY_API_TOKEN:-} ]] || printf ' RAILWAY_API_TOKEN'
  [[ $method == tofu ]] || return 0
  for v in CLOUDFLARE_API_TOKEN CLOUDFLARE_ZONE_ID GHCR_PULL_USERNAME GHCR_PULL_TOKEN BETTER_AUTH_SECRET; do
    [[ -n ${!v:-} ]] || printf ' %s' "$v"
  done
  [[ -n ${GH_APP_ID:-${GITHUB_APP_ID:-}} ]] || printf ' GH_APP_ID'
}
no_tools=$(missing_tools)
no_variables=$(missing_variables)

if ((offline)); then
  say "missing tools:${no_tools:- none}"
  say "missing variables:${no_variables:- none}"
  if [[ $method == tofu ]]; then
    say "steps: find the state database (read-only), tofu init, plan limited to web and gateway,"
    say "       refuse any change other than their image, then with --execute: apply that plan,"
    say "       check the latest Railway deployments, smoke check of $gateway_url"
  else
    say "steps: find the services by name, check that each runs the expected image repository, then with"
    say "       --execute, web first: set the image, deploy, wait for SUCCESS; smoke check of $gateway_url"
  fi
  say "OK: arguments are valid"
  exit 0
fi
[[ -z $no_tools ]] || die "missing tools:$no_tools"
if [[ -n $no_variables ]]; then
  [[ $method == railway-api ]] || echo "break-glass: --method railway-api needs only RAILWAY_API_TOKEN" >&2
  die "missing variables:$no_variables"
fi

# The helper scripts write to these files under GitHub Actions: never from here. OpenTofu's debug log
# and extra arguments could print secrets or widen the plan.
unset GITHUB_ACTIONS GITHUB_ENV GITHUB_OUTPUT GITHUB_STEP_SUMMARY
for v in $(compgen -e); do
  case $v in TF_LOG | TF_LOG_* | TF_CLI_ARGS | TF_CLI_ARGS_* | TF_WORKSPACE | TF_REATTACH_PROVIDERS) unset "$v" ;; esac
done

work=$(mktemp -d "${TMPDIR:-/tmp}/gf-break-glass.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM

mask() { # hides database URLs and the value of every secret-looking variable
  local line v value names
  names=$(compgen -e | grep -Ei 'token|secret|key|password|headers|conn_str|database_url') || names=''
  while IFS= read -r line || [[ -n $line ]]; do
    for v in $names; do
      value=${!v:-}
      if ((${#value} >= 8)); then line=${line//"$value"/***}; fi
    done
    printf '%s\n' "$line"
  done | sed -E 's#postgres(ql)?://[^[:space:]"]+#postgres://***#g'
}

smoke() {
  say "smoke check of $gateway_url"
  if bash "${BREAK_GLASS_SMOKE:-$root/tests/e2e/smoke-deployed.sh}" "$gateway_url" "$issuer" gfct; then
    say "DONE: $env_name redeployed and answering"
    return 0
  fi
  echo "break-glass: the images are deployed on Railway but the smoke check failed (DNS, TLS or the app itself): see the runbook" >&2
  exit 3
}

# ---------------------------------------------------------------- method tofu
web_address=module.railway.railway_service.web
gateway_address=module.railway.railway_service.gateway

# plan_problems <plan.json>: one line per reason to refuse the plan, nothing when it is accepted.
# Prints names of resources, attributes and variables, never a value. Accepted, and nothing else:
# - no-op on any resource, reads of data sources;
# - an in-place update of the web and gateway services whose only differences are source.image.image,
#   equal to the requested image, and live_changes (what the provider found different on Railway).
# So a deployment value missing here, or different from production's, refuses the plan instead of
# deleting or changing it on the running service.
plan_problems() {
  jq -r --arg web "$web_address" --arg gateway "$gateway_address" --arg web_image "$web_image" --arg gateway_image "$gateway_image" '
    def object: if type == "object" then . else {} end;
    def changed($b; $a): [(($b | object) + ($a | object) | keys[]) as $k | select(($b | object)[$k] != ($a | object)[$k]) | $k];
    def names($b; $a): (($a // []) - ($b // []) | map("+" + .)) + (($b // []) - ($a // []) | map("-" + .)) | join(" ");
    def settings: del(.live_changes) | del(.source.image.image);
    def detail($b; $a): . as $k
      | if $k == "secret_variable_names" then "secret variables \(names($b[$k]; $a[$k]))"
        elif ($b[$k] | type) == "object" and ($a[$k] | type) == "object" then "\($k) (\(changed($b[$k]; $a[$k]) | join(", ")))"
        else $k end;
    def service($image):
      .change as $c | ($c.before | object | settings) as $b | ($c.after | object | settings) as $a
      | ( if $c.actions != ["no-op"] and $c.actions != ["update"] then "\($c.actions | join("+")): only an in-place update is accepted" else empty end ),
        ( if $c.after.source.image.image != $image then "the planned image is not the requested one" else empty end ),
        ( changed($b; $a)[] | "would also change \(detail($b; $a))" ),
        ( ($c.after_unknown | object | settings) | paths(. == true) | "\(map(tostring) | join(".")) is unknown until the apply" );
    if (type != "object") or (.format_version | type) != "string" or (.resource_changes | type) != "array" or (.errored // false) != false
    then "not a complete plan (tofu show -json)"
    else
      ( ($web, $gateway) as $address | select([.resource_changes[] | select(.address == $address)] | length != 1) | "\($address): not in the plan" ),
      ( .resource_changes[]
        | (if (.change | type) != "object" or (.change.actions | type) != "array" then "malformed entry"
           elif .change.importing != null or .deposed != null then "import or deposed object"
           elif .address == $web then service($web_image)
           elif .address == $gateway then service($gateway_image)
           elif .change.actions == ["no-op"] or (.mode == "data" and .change.actions == ["read"]) then empty
           else "\(.change.actions | join("+")): only web and gateway may change" end) as $why
        | "\(.address // "?"): \($why)" )
    end' "$1"
}

tofu_failed() { # tofu_failed <what>: masked end of the private log, then exit
  echo "break-glass: $1 failed. OpenTofu's error:" >&2
  if grep -q 'Error:' "$work/tofu.log"; then sed -n '/Error:/,$p' "$work/tofu.log"; else tail -n 20 "$work/tofu.log"; fi |
    head -n 60 | mask | sed 's/^/  /' >&2 || true # head may close the pipe early
  die "$1 failed, see above${2:-}"
}

run_tofu() { # run_tofu <what> <arguments…>: output kept in the private log
  local what=$1
  shift
  "$tofu_bin" -chdir="$root/infra/envs/$env_name" "$@" >"$work/tofu.log" 2>&1 || tofu_failed "$what"
}

redeploy_tofu() {
  # shellcheck source=infra/scripts/tofu-env.sh
  source "$here/tofu-env.sh"
  if [[ -z ${PG_CONN_STR:-} ]]; then
    PG_CONN_STR=$(bash "$root/infra/bootstrap/create-tfstate-db.sh" --print-only --print | sed -n 's/^PG_CONN_STR=//p') || PG_CONN_STR=''
    [[ -n $PG_CONN_STR ]] || die "the state database was not found; --method railway-api does not need it"
  fi
  export PG_CONN_STR
  # Private working directory: neither the clone's .terraform nor its lock file is touched. The
  # provider cache is kept between runs, so that a drill prepares the machine for an incident.
  export TF_DATA_DIR=$work/tofu-data
  export TF_PLUGIN_CACHE_DIR=${TF_PLUGIN_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/gitfacet/tofu-plugins}
  mkdir -p "$TF_PLUGIN_CACHE_DIR"
  # skip_*_creation: read the existing state, never create an empty one.
  run_tofu "tofu init" init -input=false -no-color -lockfile=readonly \
    -backend-config=skip_schema_creation=true -backend-config=skip_table_creation=true -backend-config=skip_index_creation=true

  run_tofu "reading the current images" output -no-color -json deployed_images
  local current_web current_gateway
  current_web=$(jq -r '.web // empty' "$work/tofu.log" 2>/dev/null) || current_web=''
  current_gateway=$(jq -r '.gateway // empty' "$work/tofu.log" 2>/dev/null) || current_gateway=''
  [[ $current_web =~ $web_re && $current_gateway =~ $gateway_re ]] || die "the state of $env_name does not record the current images"
  say "current web:     $current_web"
  say "current gateway: $current_gateway"
  web_image=${web_image:-$current_web}
  gateway_image=${gateway_image:-$current_gateway}

  # A dry run takes no lock, so that it never delays a deployment in progress.
  local lock=-lock=false
  ((!execute)) || lock=-lock-timeout=2m
  run_tofu "tofu plan" plan -input=false -no-color "$lock" -out="$work/plan.bin" \
    -target="$web_address" -target="$gateway_address" -var "gateway_image=$gateway_image" -var "web_image=$web_image"
  "$tofu_bin" -chdir="$root/infra/envs/$env_name" show -no-color -json "$work/plan.bin" >"$work/plan.json" 2>/dev/null || die "the plan cannot be read"
  local problems
  problems=$(plan_problems "$work/plan.json") || die "the plan cannot be checked"
  if [[ -n $problems ]]; then
    echo "break-glass: plan refused, nothing applied. Only the images may change:" >&2
    printf '%s\n' "$problems" | sed 's/^/  /' >&2
    die "load the exact deployment values of $env_name and use the commit that is deployed, or use --method railway-api"
  fi
  local changes
  changes=$(jq -r '.resource_changes[] | select(.change.actions == ["update"])
    | "\(.address | split(".") | last): "
      + (.change | if .before.source.image.image == .after.source.image.image then "\(.after.source.image.image), sent again"
          else "\(.before.source.image.image) -> \(.after.source.image.image)" end)
      + (.change.before.live_changes // [] | length | if . > 0 then " (Railway differs from the state on \(.) point(s))" else "" end)' "$work/plan.json")
  if [[ -z $changes ]]; then
    say "nothing to change: OpenTofu already records these images as deployed, so it would start no deployment."
    say "To force a new deployment of the same images, use --method railway-api."
    return 0
  fi
  say "plan accepted, only these images change:"
  printf '%s\n' "$changes" | sed 's/^/  /'
  if ((!execute)); then
    say "dry run: nothing was changed. Add --execute --confirm $project to redeploy."
    return 0
  fi

  say "applying (web first, then gateway; Railway keeps the previous version if a deployment fails)"
  local line
  "$tofu_bin" -chdir="$root/infra/envs/$env_name" apply -input=false -no-color -lock-timeout=2m "$work/plan.bin" 2>&1 |
    tee "$work/tofu.log" | while IFS= read -r line; do case $line in module.*) echo "  $line" ;; esac; done ||
    tofu_failed "tofu apply" "; before this run: $current_web and $current_gateway"
  bash "$here/assert-railway-deployments.sh" "$root/infra/envs/$env_name" || die "a Railway deployment is not healthy"
  smoke
}

# ---------------------------------------------------------------- method railway-api
# GraphQL variables ($e…), not shell expansions.
# shellcheck disable=SC2016
instance_query='query ServiceInstance($e: String!, $s: String!) { serviceInstance(environmentId: $e, serviceId: $s) { source { image repo } latestDeployment { id status } } }'
# shellcheck disable=SC2016
image_mutation='mutation ServiceInstanceUpdate($e: String!, $s: String!, $i: ServiceInstanceUpdateInput!) { serviceInstanceUpdate(environmentId: $e, serviceId: $s, input: $i) }'
# shellcheck disable=SC2016
deploy_mutation='mutation ServiceInstanceDeployV2($e: String!, $s: String!) { serviceInstanceDeployV2(environmentId: $e, serviceId: $s) }'
# shellcheck disable=SC2016
deployment_query='query Deployment($id: String!) { deployment(id: $id) { id status } }'

service_ids() { # service_ids <service>: sets env_id and service_id
  local ids
  ids=$(bash "$here/railway-ids.sh" "$project" "$railway_env" "$1") || die "service $1 not found in $project / $railway_env"
  env_id=$(sed -n 's/^RAILWAY_ENVIRONMENT_ID=//p' <<<"$ids")
  service_id=$(sed -n 's/^RAILWAY_SERVICE_ID=//p' <<<"$ids")
}

current_image() { # prints the image configured on $service_id
  local data
  data=$(railway_gql "$instance_query" "$(jq -cn --arg e "$env_id" --arg s "$service_id" '{e: $e, s: $s}')") || return 1
  jq -r '.serviceInstance.source.image // empty' <<<"$data"
}

deploy_image() { # deploy_image <service> <image>
  local vars data id status='' last='' deadline
  vars=$(jq -cn --arg e "$env_id" --arg s "$service_id" --arg i "$2" '{e: $e, s: $s, i: {source: {image: $i}}}')
  data=$(railway_gql "$image_mutation" "$vars") || die "$1: Railway refused the image"
  [[ $(jq -r '.serviceInstanceUpdate' <<<"$data") == true && $(current_image) == "$2" ]] || die "$1: Railway did not record the image; no deployment started"
  data=$(railway_gql "$deploy_mutation" "$(jq -c 'del(.i)' <<<"$vars")") || die "$1: the image is set but the deployment did not start; run the command again"
  id=$(jq -r '.serviceInstanceDeployV2 // empty' <<<"$data")
  [[ -n $id ]] || die "$1: Railway returned no deployment"
  deadline=$((SECONDS + ${BREAK_GLASS_DEPLOY_TIMEOUT:-900}))
  while :; do
    # An unreadable status is not a failed deployment: keep asking until the deadline.
    if data=$(railway_gql "$deployment_query" "$(jq -cn --arg id "$id" '{id: $id}')"); then status=$(jq -r '.deployment.status // empty' <<<"$data"); fi
    [[ $status == "$last" ]] || say "$1: deployment $id is $status"
    last=$status
    case $status in
      SUCCESS | SLEEPING) return 0 ;;
      FAILED | CRASHED | REMOVED | SKIPPED) die "$1: deployment $id is $status; Railway keeps serving the previous version. Its logs are in the Railway dashboard" ;;
    esac
    ((SECONDS < deadline)) || die "$1: deployment $id is still ${status:-unknown}; follow it in the Railway dashboard"
    sleep "${BREAK_GLASS_POLL_INTERVAL:-10}"
  done
}

redeploy_railway_api() {
  # shellcheck source=infra/scripts/railway-gql.sh
  source "$here/railway-gql.sh"
  local service image repository now env_id service_id
  # Check every service before changing any. The gateway needs web, so web goes first.
  for service in web gateway; do
    if [[ $service == web ]]; then image=$web_image repository=ghcr.io/gitfacet/gitfacet-web; else image=$gateway_image repository=ghcr.io/gitfacet/gitfacet-gateway-saas; fi
    [[ -n $image ]] || continue
    service_ids "$service"
    now=$(current_image) || die "$service: its current image cannot be read"
    case $now in
      "$repository"@* | "$repository":*) ;;
      *) die "$service: runs '${now:-no image}', not an image of $repository; refusing to touch it" ;;
    esac
    say "$service: $now -> $image"
  done
  if ((!execute)); then
    say "dry run: nothing was changed. Add --execute --confirm $project to redeploy."
    return 0
  fi
  for service in web gateway; do
    if [[ $service == web ]]; then image=$web_image; else image=$gateway_image; fi
    [[ -n $image ]] || continue
    service_ids "$service"
    deploy_image "$service" "$image"
  done
  say "WARNING: the OpenTofu state still records the previous images. Until it is reconciled, a"
  say "WARNING: cd-saas run can put them back: see \"After the incident\" in the runbook."
  smoke
}

if [[ $method == tofu ]]; then redeploy_tofu; else redeploy_railway_api; fi
