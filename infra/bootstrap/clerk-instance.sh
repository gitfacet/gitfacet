#!/usr/bin/env bash
# clerk-instance.sh <check|apply|verify> <env> [--rewrite-secrets]
#
# Creates and publishes the Clerk sign-in instance of one environment, as declared in
# infra/bootstrap/clerk-instances.json (application name, production domain, instance type, GitHub
# environments that receive the values). Uses Clerk's account-level Platform API.
#
#   check <env>   read-only. Shows what exists at Clerk and in GitHub and what `apply` would change.
#                 Exit 0 when in sync, 2 when `apply` would change something, 1 on error.
#   apply <env>   "lookup, else create": creates the application (or only its production instance)
#                 when absent, validates what Clerk returned, then publishes to every declared
#                 GitHub environment: secrets CLERK_SECRET_KEY and NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY,
#                 variables OIDC_ISSUER and (custom domain only) CLERK_DNS_RECORDS. A second run
#                 sends no write. Secrets cannot be read back from GitHub: they are written when
#                 missing, when this run created the instance, or with --rewrite-secrets.
#                 Exit 0 or 1.
#   verify <env>  asks Clerk to check the DNS records (a 409 "already running" is fine) and waits
#                 until DNS and certificates are complete. A pending mail check is only a warning.
#                 Waits CLERK_VERIFY_TIMEOUT seconds (default 900), polling every
#                 CLERK_VERIFY_INTERVAL (default 30), asking for a new check at most every 240 s.
#                 Exit 0 when complete, 1 otherwise (with the command to resume).
#
# Never deletes an application or an instance, never changes a domain, never rotates a key: when
# Clerk differs from the declaration, it stops and says how. Secret keys are requested only for the
# one application being converged, only by `apply`; they are never printed, live only in a
# temporary directory (mode 700, removed on exit), and reach `gh secret set` on standard input.
#
# Credentials, in this order:
#   CLERK_PLATFORM_API_KEY  an account-level key (ak_…), sent by curl in an Authorization header;
#   otherwise the logged-in `clerk` command-line tool (`clerk auth login`), whose own credentials
#   stay in the system keychain.
#   CLERK_PLATFORM_API_URL  must be unset or https://api.clerk.com: the `clerk` tool reads it too,
#                           so any other value would receive its session token. A loopback
#                           http://127.0.0.1:<port> or http://localhost:<port> is accepted only
#                           with CLERK_INSTANCE_TEST_MOCK=1, which the dry run sets for its mock.
#   CLERK_OAUTH_BASE_URL, CLERK_OAUTH_CLIENT_ID, CLERK_BACKEND_API_URL, CLERK_DASHBOARD_URL and
#   CLERK_CONFIG_DIR must be unset: the `clerk` tool reads them too (it sends its refresh token to
#   <CLERK_OAUTH_BASE_URL>/oauth/token), so any of them could redirect its credentials.
# GitHub: the target repository comes from the declaration ("repository") and is passed to every
# `gh` call; GH_HOST must be unset, and GH_REPO / GH_REPOSITORY, when set, must name that same
# repository. Other inputs: CLERK_INSTANCES_FILE (declaration, default next to this script), the
# logged-in `gh` command-line tool. Exit 64 on bad usage.
# Tracing off: under `bash -x`, every line handling a secret key would print it.
{ set +x; } 2>/dev/null
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

usage() {
  echo "usage: clerk-instance.sh <check|apply|verify> <env> [--rewrite-secrets]" >&2
  exit 64
}
(($# >= 2 && $# <= 3)) || usage
verb=$1 env_name=$2 rewrite_secrets=0
case $verb in check | apply | verify) ;; *) usage ;; esac
if (($# == 3)); then
  [[ $3 == --rewrite-secrets && $verb == apply ]] || usage
  rewrite_secrets=1
fi

decl_file=${CLERK_INSTANCES_FILE:-$here/clerk-instances.json}
api_base=${CLERK_PLATFORM_API_URL:-https://api.clerk.com}
api_base=${api_base%/}

# Applications of the Clerk workspace that belong to something else: never converged, never asked
# for keys. A declaration naming one of them is refused.
forbidden_ids=(app_3NJw0mNu9OihSo1MJIaBcemUXBs app_3NFd4BBoTh4eQpIo7ApSxCV6rk3)
forbidden_names=(gitfacet-loadtest "My Application")

log() { echo "clerk-instance: $*" >&2; }
die() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=Clerk instance $env_name::$*"; else log "ERROR: $*"; fi
  exit 1
}

# Checked before any request and before the `clerk` tool ever runs (it reads the same variable).
if [[ $api_base != https://api.clerk.com ]]; then
  if [[ ${CLERK_INSTANCE_TEST_MOCK:-} == 1 && $api_base =~ ^http://(127\.0\.0\.1|localhost):[0-9]{1,5}$ ]]; then
    log "test mode: Clerk Platform API at $api_base (CLERK_INSTANCE_TEST_MOCK=1)"
  else
    die "CLERK_PLATFORM_API_URL is set to '$api_base': only https://api.clerk.com is accepted (a loopback mock only with CLERK_INSTANCE_TEST_MOCK=1). Unset it (unset CLERK_PLATFORM_API_URL), then re-run"
  fi
fi
# The `clerk` tool (4.7.0) also reads these: each one could send its session or refresh token, or
# read its credentials, somewhere else. The dry run needs none of them, so no test exception.
for v in CLERK_OAUTH_BASE_URL CLERK_OAUTH_CLIENT_ID CLERK_BACKEND_API_URL CLERK_DASHBOARD_URL CLERK_CONFIG_DIR; do
  [[ -z ${!v+set} ]] || die "$v is set: the clerk command-line tool would use it for its credentials. Unset it (unset $v), then re-run"
done

tmp=$(mktemp -d)
chmod 700 "$tmp"
trap 'rm -rf "$tmp"' EXIT

# --- Declaration -------------------------------------------------------------------------------
[[ -r $decl_file ]] || die "declaration file not found: $decl_file"
entry=$(jq -c --arg e "$env_name" '.environments[$e] // empty' "$decl_file")
[[ -n $entry ]] || die "no environment \"$env_name\" in $decl_file (declared: $(jq -r '.environments | keys | join(", ")' "$decl_file"))"
[[ $(jq -r '.enabled != false' <<<"$entry") == true ]] || die "environment \"$env_name\" is declared with \"enabled\": false in $decl_file; set it to true (or remove the field) to manage it"
repo=$(jq -r '.repository // empty' "$decl_file")
[[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "$decl_file has no valid \"repository\" (owner/name) to publish to"
# gh would otherwise let the environment choose the host or the repository the secrets go to.
[[ -z ${GH_HOST+set} ]] || die "GH_HOST is set: the secrets would go to that host. Unset it (unset GH_HOST), then re-run"
for v in GH_REPO GH_REPOSITORY; do
  [[ -z ${!v:-} || ${!v} == "$repo" ]] || die "$v names ${!v}, but $decl_file publishes to $repo. Unset it (unset $v), then re-run"
done
app_name=$(jq -r '.application // empty' <<<"$entry")
domain=$(jq -r '.domain // empty' <<<"$entry")
instance_type=$(jq -r '.instance // empty' <<<"$entry")
mapfile -t gh_envs < <(jq -r '.github_environments // [] | .[]' <<<"$entry")
[[ -n $app_name ]] || die "environment \"$env_name\" has no \"application\" in $decl_file"
((${#gh_envs[@]} > 0)) || die "environment \"$env_name\" has no \"github_environments\" in $decl_file"
for n in "${forbidden_names[@]}"; do
  [[ $app_name != "$n" ]] || die "the application \"$app_name\" is not managed by this project; choose another name in $decl_file"
done
case $instance_type in
  production)
    [[ $domain =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$ ]] ||
      die "environment \"$env_name\" declares a production instance but its domain (\"$domain\") is not a domain name"
    ;;
  development)
    [[ -z $domain ]] || die "environment \"$env_name\" declares a development instance with a domain; a development instance has none (set \"domain\": null)"
    ;;
  *) die "environment \"$env_name\": \"instance\" must be \"production\" or \"development\", not \"$instance_type\"" ;;
esac
for g in "${gh_envs[@]}"; do
  [[ $g =~ ^[A-Za-z0-9._-]+$ ]] || die "invalid GitHub environment name in $decl_file: $g"
done

# --- Platform API transport --------------------------------------------------------------------
# clerk_api METHOD PATH [JSON]: sets $status and leaves the body in $tmp/body (which may hold
# secret keys, so it is never printed). PATH starts with /platform/.
mode=cli
if [[ -n ${CLERK_PLATFORM_API_KEY:-} ]]; then
  [[ $CLERK_PLATFORM_API_KEY == ak_?* ]] || die "CLERK_PLATFORM_API_KEY is set but is not an account-level key (expected ak_…; value not shown)"
  mode=key
  umask 077
  printf 'Authorization: Bearer %s\n' "$CLERK_PLATFORM_API_KEY" >"$tmp/auth"
elif ! command -v clerk >/dev/null 2>&1; then
  die "no Clerk credentials: install the Clerk command-line tool and run 'clerk auth login' (or set CLERK_PLATFORM_API_KEY to an ak_ key)"
fi
status=''
clerk_api() {
  local method=$1 path=$2 data=${3:-} f
  # A server decodes %-escapes and resolves "..": either could make a path name another
  # application than the one compared below. Refused before anything else.
  if [[ $path == *%* || $path == *..* || $path =~ [[:space:][:cntrl:]] ]]; then
    die "refusing to send $method: the path contains '%', '..', a space or a control character (${path%%\?*})"
  fi
  # No request at all, keys or not, may name an application this project does not own.
  for f in "${forbidden_ids[@]}"; do
    [[ $path != *"$f"* ]] || die "refusing to send $method ${path%%\?*}: $f is not managed by this project"
  done
  : >"$tmp/body"
  if [[ $mode == key ]]; then
    local args=(-sS --max-time 60 -o "$tmp/body" -w '%{http_code}' -X "$method" -H @"$tmp/auth" -H 'Accept: application/json')
    [[ -z $data ]] || args+=(-H 'Content-Type: application/json' --data-binary @-)
    status=$(curl "${args[@]}" "$api_base/v1$path" <<<"$data" 2>"$tmp/err") || status=000
  else
    local args=(api --platform --include)
    [[ $method == GET ]] || args+=(-X "$method" --yes)
    [[ -z $data ]] || args+=(-d "$data")
    CLERK_MODE=agent clerk "${args[@]}" "$path" >"$tmp/body" 2>"$tmp/err" </dev/null || true
    status=$(sed -nE 's/^HTTP ([0-9]{3}).*/\1/p' "$tmp/err" | head -1)
    status=${status:-000}
  fi
  if [[ $status == 401 || ($status == 000 && $mode == cli) ]]; then
    die "Clerk refused the credentials ($method $path: HTTP $status). Run 'clerk auth login' (or set CLERK_PLATFORM_API_KEY), then re-run: bash infra/bootstrap/clerk-instance.sh $verb $env_name"
  fi
}
# Short, secret-free description of an error answer.
api_error() {
  jq -r '[.errors[]? | (.code // "") + ": " + (.long_message // .message // "")] | join("; ") | .[0:400]' "$tmp/body" 2>/dev/null || true
}
expect() { # expect <allowed statuses…> -- <what>
  local s what
  for s in "$@"; do
    [[ $s == -- ]] && break
    [[ $status == "$s" ]] && return 0
  done
  what=${*: -1}
  die "$what: Clerk answered HTTP $status ($(api_error)). Nothing more was sent."
}

# --- Clerk state -------------------------------------------------------------------------------
# valid_id <prefix> <value> <what>: every identifier Clerk returns is checked before any use (in a
# path or in a request body).
valid_id() {
  [[ $2 =~ ^${1}_[A-Za-z0-9]+$ ]] || die "Clerk returned an invalid $3 id ('${2:0:80}', expected $1_ and letters or digits); nothing more was sent"
}
# Lookup by name, without secret keys; only names and ids are kept.
app_id=''
lookup_app() {
  clerk_api GET '/platform/applications?include_secret_keys=false&limit=500'
  expect 200 -- "listing the Clerk applications"
  local matches
  # One page holds at most 500 applications: a full page could hide the declared one, which would
  # then be created twice.
  if (($(jq '(if type == "array" then . else .data end) | length' "$tmp/body") >= 500)); then
    die "the Clerk workspace lists 500 applications or more; this script reads one page of 500 and could miss \"$app_name\". Delete unused applications, or add pagination, then re-run"
  fi
  matches=$(jq -c --arg n "$app_name" '[(if type == "array" then . else .data end)[] | select(.name == $n) | .application_id]' "$tmp/body")
  : >"$tmp/body"
  case $(jq length <<<"$matches") in
    0) app_id='' ;;
    1)
      app_id=$(jq -r '.[0]' <<<"$matches")
      valid_id app "$app_id" application
      ;;
    *) die "several Clerk applications are named \"$app_name\" ($(jq -r 'join(", ")' <<<"$matches")): rename or delete the extra ones in Clerk, then re-run" ;;
  esac
  local f
  for f in "${forbidden_ids[@]}"; do
    [[ $app_id != "$f" ]] || die "the application named \"$app_name\" ($app_id) is not managed by this project"
  done
}

# Reads the application (secret keys only when $1 == true) into $tmp/app.json.
read_app() {
  # clerk_api refuses any path naming a forbidden id, so a created or adopted id is covered too.
  clerk_api GET "/platform/applications/$app_id?include_secret_keys=$1"
  expect 200 -- "reading the Clerk application $app_name ($app_id)"
  mv "$tmp/body" "$tmp/app.json"
  # A recognisable answer only: without it, a missing instance could not be told from a changed
  # format, and apply would try to create one.
  jq -e --arg id "$app_id" '.application_id == $id and (.instances | type == "array")
    and all(.instances[]; (.instance_id | type == "string") and (.environment_type | type == "string"))' \
    "$tmp/app.json" >/dev/null ||
    die "Clerk's answer for $app_name ($app_id) has no recognisable \"instances\" list; nothing was changed. Check the Platform API's answer format before re-running"
}

# Fills inst_id, inst_pk (and, from an app read with secrets, inst_sk) for the declared type.
inst_id='' inst_pk='' inst_sk='' dev_inst_id=''
pick_instance() {
  inst_id=$(jq -r --arg t "$instance_type" '[.instances[]? | select(.environment_type == $t)][0].instance_id // empty' "$tmp/app.json")
  inst_pk=$(jq -r --arg t "$instance_type" '[.instances[]? | select(.environment_type == $t)][0].publishable_key // empty' "$tmp/app.json")
  inst_sk=$(jq -r --arg t "$instance_type" '[.instances[]? | select(.environment_type == $t)][0].secret_key // empty' "$tmp/app.json")
  dev_inst_id=$(jq -r '[.instances[]? | select(.environment_type == "development")][0].instance_id // empty' "$tmp/app.json")
  [[ -z $inst_id ]] || valid_id ins "$inst_id" instance
  [[ -z $dev_inst_id ]] || valid_id ins "$dev_inst_id" "development instance"
}

# The primary domain of the declared instance → $tmp/domain.json; refuses anything ambiguous or
# different from the declaration.
dom_id=''
read_domain() {
  clerk_api GET "/platform/applications/$app_id/domains"
  expect 200 -- "listing the domains of $app_name ($app_id)"
  local primary names
  primary=$(jq -c --arg t "$instance_type" '[(if type == "array" then . else .data end)[]
    | select((.is_satellite // false) == false and (.is_provider_domain // false) == false)
    | select((.instance.environment_type // $t) == $t)]' "$tmp/body")
  names=$(jq -r '[.[].name] | join(", ")' <<<"$primary")
  case $(jq length <<<"$primary") in
    0) die "the $instance_type instance of $app_name ($app_id) has no domain, but $decl_file declares $domain. Add it in Clerk, or fix the declaration; this script never changes a domain" ;;
    1) ;;
    *) die "the $instance_type instance of $app_name ($app_id) has several primary domains ($names); expected only $domain. This script never changes a domain: resolve it in Clerk, then re-run" ;;
  esac
  [[ $names == "$domain" ]] || die "the $instance_type instance of $app_name ($app_id) uses the domain $names, but $decl_file declares $domain. This script never changes a domain: fix the declaration, or change the domain in Clerk, then re-run"
  jq '.[0]' <<<"$primary" >"$tmp/domain.json"
  dom_id=$(jq -r '.id // empty' "$tmp/domain.json")
  valid_id dmn "$dom_id" domain
}

# Front-end host encoded in a publishable key (pk_live_/pk_test_ + base64("<host>$")), or empty.
pk_host() {
  local b64 decoded
  [[ $1 =~ ^pk_(live|test)_([A-Za-z0-9+/_-]+=*)$ ]] || return 0
  b64=${BASH_REMATCH[2]%%=*}
  b64=${b64//-/+} b64=${b64//_//}
  while ((${#b64} % 4)); do b64+='='; done
  decoded=$(printf '%s' "$b64" | base64 -d 2>/dev/null | tr -d '\0') || return 0
  [[ $decoded =~ ^([a-z0-9.-]+)\$$ ]] && printf '%s' "${BASH_REMATCH[1]}"
  return 0
}

# Desired GitHub values, computed from Clerk: want_issuer, want_dns ("" when none).
want_issuer='' want_dns=''
desired_values() {
  local host
  host=$(pk_host "$inst_pk")
  if [[ $instance_type == production ]]; then
    want_issuer="https://clerk.$domain"
    # Required DNS targets → {"clerk_<host>_<type>": {name, type, data, proxied: false}}, the format
    # read by infra/scripts/clerk-dns-records-check.sh and module.dns_clerk.
    want_dns=$(jq -c '[.dns_targets[]? | select(.required != false)] | map({
        key: ("clerk_" + (.host | ascii_downcase | gsub("[^a-z0-9]+"; "_") | ltrimstr("_") | rtrimstr("_"))
              + "_" + (.record_type | ascii_downcase)),
        value: {name: .host, type: .record_type, data: .value, proxied: false}}) | from_entries' "$tmp/domain.json")
  else
    want_issuer="https://$host"
    want_dns=''
  fi
}

# Validation before anything is published. Lists every problem, then fails.
validate() {
  local problems=() host fapi
  local want_kind=live
  [[ $instance_type == production ]] || want_kind='test'
  [[ -n $inst_id ]] || problems+=("Clerk returned no $instance_type instance for $app_name")
  [[ $inst_pk == pk_${want_kind}_?* ]] || problems+=("the publishable key of the $instance_type instance is not a pk_${want_kind}_ key")
  if [[ $verb == apply ]]; then
    [[ $inst_sk == sk_${want_kind}_?* ]] || problems+=("the secret key of the $instance_type instance is missing or is not an sk_${want_kind}_ key (value not shown)")
  fi
  host=$(pk_host "$inst_pk")
  if [[ $instance_type == production ]]; then
    [[ $host == "clerk.$domain" ]] || problems+=("the publishable key names the front-end host '${host:-<undecodable>}', expected clerk.$domain")
    fapi=$(jq -r '.frontend_api_url // empty' "$tmp/domain.json")
    fapi=${fapi%/}
    [[ $fapi == "https://clerk.$domain" ]] || problems+=("Clerk gives the front-end URL '$fapi' for $domain, expected https://clerk.$domain")
    [[ $want_issuer == "https://clerk.$domain" ]] || problems+=("the issuer would be $want_issuer, expected https://clerk.$domain")
    if [[ -z $want_dns || $want_dns == '{}' ]]; then
      problems+=("Clerk returned no required DNS record for $domain")
    elif ! CLERK_DNS_RECORDS=$want_dns GITHUB_ACTIONS='' bash "$here/../scripts/clerk-dns-records-check.sh" >/dev/null 2>&1; then
      problems+=("the DNS records built from Clerk's answer do not pass infra/scripts/clerk-dns-records-check.sh")
    elif [[ $(jq -r --arg h "clerk.$domain" '[.[] | select(.name == $h and .type == "CNAME")] | length' <<<"$want_dns") != 1 ]]; then
      problems+=("Clerk's DNS records have no CNAME for clerk.$domain")
    fi
  else
    [[ $host =~ ^[a-z0-9-]+\.clerk\.accounts\.dev$ ]] || problems+=("the publishable key names '${host:-<undecodable>}', expected a <name>.clerk.accounts.dev development host")
  fi
  if ((${#problems[@]} > 0)); then
    local p
    for p in "${problems[@]}"; do log "invalid: $p"; done
    die "Clerk's answer does not match the declaration of \"$env_name\"; nothing was published to GitHub"
  fi
}

# --- GitHub state ------------------------------------------------------------------------------
# gh_state <env>: sets env_exists (0/1), cur_issuer, cur_dns (unset → "<unset>"), has_sk, has_pk.
env_exists=0 cur_issuer='' cur_dns='' has_sk=0 has_pk=0
gh_state() {
  local g=$1 out vars secrets
  env_exists=0 cur_issuer='<unset>' cur_dns='<unset>' has_sk=0 has_pk=0
  if ! out=$(gh api "repos/$repo/environments/$g" --jq .name 2>&1); then
    [[ $out == *"HTTP 404"* || $out == *"Not Found"* ]] || die "cannot read the GitHub environment $g of $repo: ${out:0:300}"
    return 0
  fi
  env_exists=1
  vars=$(gh variable list --env "$g" -R "$repo" --json name,value) || die "cannot list the variables of the GitHub environment $g"
  cur_issuer=$(jq -r '[.[] | select(.name == "OIDC_ISSUER")][0].value // "<unset>"' <<<"$vars")
  cur_dns=$(jq -r '[.[] | select(.name == "CLERK_DNS_RECORDS")][0].value // "<unset>"' <<<"$vars")
  secrets=$(gh secret list --env "$g" -R "$repo" --json name) || die "cannot list the secret names of the GitHub environment $g"
  jq -e 'any(.[]; .name == "CLERK_SECRET_KEY")' >/dev/null <<<"$secrets" && has_sk=1
  jq -e 'any(.[]; .name == "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY")' >/dev/null <<<"$secrets" && has_pk=1
  return 0
}
# Normalised JSON (key order kept), so that whitespace does not count as a difference.
same_json() { [[ $(jq -c . <<<"$1" 2>/dev/null) == "$2" ]]; }

# Compares one GitHub environment with the desired values; prints one line per item and appends
# to the "changes" array. secrets_fresh=1 means the keys are new and must be (re)written.
changes=()
plan_env() {
  local g=$1 secrets_fresh=$2
  gh_state "$g"
  if ((env_exists == 0)); then
    log "  GitHub $g: environment missing → would create it"
    changes+=("$g:env")
  fi
  if [[ $cur_issuer == "$want_issuer" ]]; then
    log "  GitHub $g: OIDC_ISSUER = $want_issuer (in sync)"
  else
    log "  GitHub $g: OIDC_ISSUER ${cur_issuer} → $want_issuer"
    changes+=("$g:var:OIDC_ISSUER")
  fi
  if [[ -n $want_dns ]]; then
    if [[ $cur_dns != '<unset>' ]] && same_json "$cur_dns" "$want_dns"; then
      log "  GitHub $g: CLERK_DNS_RECORDS = $(jq length <<<"$want_dns") records from Clerk (in sync)"
    else
      if [[ $cur_dns == '<unset>' ]]; then
        log "  GitHub $g: CLERK_DNS_RECORDS <unset> → $(jq length <<<"$want_dns") records from Clerk"
      else
        log "  GitHub $g: CLERK_DNS_RECORDS differs from Clerk's $(jq length <<<"$want_dns") records → would replace it"
      fi
      changes+=("$g:var:CLERK_DNS_RECORDS")
    fi
  fi
  local name present
  for name in CLERK_SECRET_KEY NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY; do
    present=$has_sk
    [[ $name == CLERK_SECRET_KEY ]] || present=$has_pk
    if ((present == 0)); then
      log "  GitHub $g: secret $name missing → would set it"
      changes+=("$g:secret:$name")
    elif ((secrets_fresh)); then
      log "  GitHub $g: secret $name present → would overwrite it (new keys or --rewrite-secrets)"
      changes+=("$g:secret:$name")
    else
      log "  GitHub $g: secret $name present (value cannot be read back, not compared)"
    fi
  done
}

publish() {
  local c g kind name value policies
  local stress_policy_done=0
  for c in "${changes[@]}"; do
    IFS=: read -r g kind name <<<"$c"
    case $kind in
      env)
        gh api -X PUT "repos/$repo/environments/$g" --silent || die "could not create the GitHub environment $g"
        log "  GitHub $g: environment created"
        ;;
      var)
        value=$want_issuer
        [[ $name == OIDC_ISSUER ]] || value=$want_dns
        gh variable set "$name" --env "$g" -R "$repo" --body "$value" >/dev/null || die "could not set the variable $name of $g"
        log "  GitHub $g: variable $name set"
        ;;
      secret)
        if [[ $g == stress && $stress_policy_done == 0 ]]; then
          gh api -X PUT "repos/$repo/environments/stress" \
            -F 'deployment_branch_policy[protected_branches]=false' \
            -F 'deployment_branch_policy[custom_branch_policies]=true' \
            --silent || die "could not restrict the GitHub environment stress to main"
          policies=$(gh api "repos/$repo/environments/stress/deployment-branch-policies") || die "could not list the deployment branch policies for stress"
          if ! jq -e 'any(.branch_policies[]?; .name == "main")' <<<"$policies" >/dev/null; then
            gh api -X POST "repos/$repo/environments/stress/deployment-branch-policies" \
              -f name=main -f type=branch --silent || die "could not create the main deployment branch policy for stress"
          fi
          stress_policy_done=1
          log "  GitHub stress: deployment branch policy restricted to main"
        fi
        value=$inst_sk
        [[ $name == CLERK_SECRET_KEY ]] || value=$inst_pk
        printf '%s' "$value" | gh secret set "$name" --env "$g" -R "$repo" >/dev/null || die "could not set the secret $name of $g"
        log "  GitHub $g: secret $name set"
        ;;
    esac
  done
  value=''
}

# --- Verbs -------------------------------------------------------------------------------------
do_check() {
  local clerk_changes=0
  lookup_app
  if [[ -z $app_id ]]; then
    log "Clerk: application \"$app_name\" not found → apply would create it (instances: development + $instance_type${domain:+, domain $domain})"
    log "  GitHub ${gh_envs[*]}: apply would publish the new keys, OIDC_ISSUER${domain:+ and CLERK_DNS_RECORDS}"
    log "result: would change (exit 2)"
    exit 2
  fi
  read_app false
  pick_instance
  if [[ -z $inst_id ]]; then
    log "Clerk: application \"$app_name\" ($app_id) has no $instance_type instance → apply would create it${domain:+ with the domain $domain}"
    log "result: would change (exit 2)"
    exit 2
  fi
  log "Clerk: application \"$app_name\" ($app_id), $instance_type instance $inst_id"
  if [[ $instance_type == production ]]; then
    read_domain
    log "Clerk: domain $domain ($dom_id), front end $(jq -r '.frontend_api_url' "$tmp/domain.json")"
  fi
  desired_values
  validate
  local g
  for g in "${gh_envs[@]}"; do plan_env "$g" 0; done
  if ((clerk_changes == 0 && ${#changes[@]} == 0)); then
    log "result: in sync (exit 0)"
    exit 0
  fi
  log "result: would change ${#changes[@]} item(s) in GitHub (exit 2): ${changes[*]}"
  exit 2
}

do_apply() {
  local created=0 body
  lookup_app
  if [[ -z $app_id ]]; then
    if [[ $instance_type == production ]]; then
      body=$(jq -cn --arg n "$app_name" --arg d "$domain" '{name: $n, domain: $d, environment_types: ["development", "production"]}')
    else
      body=$(jq -cn --arg n "$app_name" '{name: $n, environment_types: ["development"]}')
    fi
    log "Clerk: creating application \"$app_name\"${domain:+ with domain $domain}"
    clerk_api POST /platform/applications "$body"
    [[ $status != 402 ]] || die "Clerk refused to create the application with HTTP 402 (payment required: $(api_error)). The Clerk plan of this workspace does not allow it; upgrade the plan, then re-run. Nothing else was sent."
    expect 200 201 -- "creating the application $app_name"
    app_id=$(jq -r '.application_id // empty' "$tmp/body")
    : >"$tmp/body"
    [[ -n $app_id ]] || die "Clerk created \"$app_name\" but returned no application id; run check $env_name before anything else"
    valid_id app "$app_id" application
    log "Clerk: application created ($app_id)"
    created=1
  else
    log "Clerk: application \"$app_name\" exists ($app_id): adopted"
  fi
  read_app true
  pick_instance
  if [[ -z $inst_id ]]; then
    [[ $instance_type == production ]] || die "application $app_name ($app_id) has no development instance; this script does not create one"
    [[ -n $dev_inst_id ]] || die "application $app_name ($app_id) has no development instance to clone the production instance from"
    body=$(jq -cn --arg d "$domain" --arg c "$dev_inst_id" '{domain: $d, environment_type: "production", clone_instance_id: $c}')
    log "Clerk: creating the production instance of $app_name with domain $domain"
    clerk_api POST "/platform/applications/$app_id/instances" "$body"
    [[ $status != 402 ]] || die "Clerk refused to create the production instance with HTTP 402 (payment required: $(api_error)). The Clerk plan of this workspace does not allow it; upgrade the plan, then re-run. Nothing else was sent."
    expect 200 201 -- "creating the production instance of $app_name"
    : >"$tmp/body"
    created=1
    read_app true
    pick_instance
  fi
  [[ $instance_type != production ]] || read_domain
  desired_values
  validate
  log "Clerk: $instance_type instance $inst_id validated (issuer $want_issuer)"
  local g fresh=$((created || rewrite_secrets))
  for g in "${gh_envs[@]}"; do plan_env "$g" "$fresh"; done
  if ((${#changes[@]} == 0)); then
    log "result: nothing to publish, already in sync"
  else
    publish
    log "result: published ${#changes[@]} item(s)"
  fi
  inst_sk=''
  if [[ $instance_type == production ]]; then
    log "next: the pipeline creates the DNS records, then run: bash infra/bootstrap/clerk-instance.sh verify $env_name"
  fi
}

do_verify() {
  local timeout_s=${CLERK_VERIFY_TIMEOUT:-900} interval=${CLERK_VERIFY_INTERVAL:-30} recheck=${CLERK_VERIFY_RECHECK:-240}
  [[ $timeout_s =~ ^[0-9]+$ && $interval =~ ^[1-9][0-9]*$ && $recheck =~ ^[0-9]+$ ]] || usage
  if [[ $instance_type != production ]]; then
    log "development instance: no domain to verify"
    return 0
  fi
  lookup_app
  [[ -n $app_id ]] || die "application \"$app_name\" not found; run: bash infra/bootstrap/clerk-instance.sh apply $env_name"
  read_app false
  pick_instance
  [[ -n $inst_id ]] || die "application $app_name has no production instance; run: bash infra/bootstrap/clerk-instance.sh apply $env_name"
  read_domain
  local deadline last_check=0 now dns ssl mail overall
  deadline=$(($(date +%s) + timeout_s))
  while :; do
    clerk_api GET "/platform/applications/$app_id/domains/$dom_id/status"
    expect 200 -- "reading the status of $domain"
    dns=$(jq -r '.dns.status // "unknown"' "$tmp/body")
    ssl=$(jq -r '.ssl.status // "unknown"' "$tmp/body")
    mail=$(jq -r '.mail.status // "n/a"' "$tmp/body")
    overall=$(jq -r '.status // "unknown"' "$tmp/body")
    log "status of $domain: dns=$dns ssl=$ssl mail=$mail overall=$overall"
    jq -r '(.dns.cnames // {}) | to_entries[] | "  record \(.value.from // .key): \(if .value.verified then "verified" else "not verified" end)"' "$tmp/body" >&2 || true
    jq -r '(.ssl_hosts // {}) | to_entries[] | "  certificate \(.key): \(.value.status // "unknown")"' "$tmp/body" >&2 || true
    if [[ $dns == complete && $ssl == complete ]] && jq -e '[(.ssl_hosts // {})[] | .status // "complete"] | all(. == "complete")' "$tmp/body" >/dev/null; then
      [[ $mail == complete || $mail == n/a ]] || log "warning: the mail check of $domain is '$mail'; sign-in works, Clerk's e-mails from $domain may wait until it completes"
      log "result: $domain verified, DNS and certificates complete"
      return 0
    fi
    now=$(date +%s)
    if [[ $dns != complete ]] && ((now - last_check >= recheck)); then
      clerk_api POST "/platform/applications/$app_id/domains/$dom_id/dns_check"
      case $status in
        200 | 201 | 202) log "asked Clerk to check the DNS records of $domain" ;;
        409) log "a DNS check of $domain is already running or ran recently (HTTP 409), waiting" ;;
        *) expect 200 -- "asking Clerk to check the DNS records of $domain" ;;
      esac
      last_check=$now
    fi
    if ((now + interval > deadline)); then
      die "$domain is not verified after ${timeout_s}s (dns=$dns ssl=$ssl). Check that the DNS records of CLERK_DNS_RECORDS exist (the pipeline creates them), then resume with: bash infra/bootstrap/clerk-instance.sh verify $env_name"
    fi
    sleep "$interval"
  done
}

case $verb in
  check) do_check ;;
  apply) do_apply ;;
  verify) do_verify ;;
esac
