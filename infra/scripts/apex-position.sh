#!/usr/bin/env bash
# apex-position.sh [--export]
# Read-only: the applied position of the apex and the production web custom domain.
#
# Default output, as KEY=value lines (also appended to $GITHUB_OUTPUT under GitHub Actions):
#   apex_mode=pages|railway        position recorded in the envs/apex-bridge state (pages if none)
#   effective_apex_mode=pages|railway
#                                  REQUESTED_APEX_MODE resolved: keep (or empty) = apex_mode
#   production=absent|ok|unreadable|no-output|invalid
#                                  what was found in the production state
#   railway_target=<host>          CNAME target of the production web domain (production=ok only)
#   verification_name=<name>       its _railway-verify record name (production=ok only)
#   verification_value=<value>     its _railway-verify record value (production=ok only)
#   production_state=<json>        where envs/apex-bridge reads production (TF_VAR_production_state),
#                                  set only when production=ok
#   kept_verification=<json>       the TXT record as last applied by envs/apex-bridge
#                                  (TF_VAR_kept_verification), empty if none
# --export prints the same decision as shell commands for envs/apex-bridge instead:
#   export TF_VAR_apex_mode=…, and TF_VAR_production_state / TF_VAR_kept_verification exported or
#   unset. Used by infra-ci.yml: eval "$(bash infra/scripts/apex-position.sh --export)".
#
# Production is only handed to OpenTofu when its state exists, can be read, and has a web_domain
# output for APEX_DOMAIN with a CNAME target. Anything else is a warning on stderr, not an error:
# the way back (pages) must never depend on production; railway is then refused by the plan.
#
# Each state is read with `tofu state pull` in a throwaway root that only declares the backend (no
# provider to download). A state that does not exist is printed as nothing (local backend) or as an
# empty document with an empty lineage (pg backend): both mean "no state". Default sources:
# schemas "site" and "prod" of the state database (PG_CONN_STR); APEX_STATE_JSON and
# PROD_STATE_JSON ({"backend": …, "config": {…}}) override them. TOFU overrides the binary.
set -euo pipefail

export_mode=0
if [[ ${1:-} == --export ]]; then
  export_mode=1
  shift
fi
if (($# != 0)); then
  echo "usage: apex-position.sh [--export]" >&2
  exit 64
fi
requested=${REQUESTED_APEX_MODE:-keep}
case $requested in
  keep | pages | railway) ;;
  *)
    echo "apex-position: REQUESTED_APEX_MODE must be keep, pages or railway, not '$requested'" >&2
    exit 64
    ;;
esac

tofu_bin=${TOFU:-tofu}
apex_domain=${APEX_DOMAIN:-gitfacet.com}
apex_src=${APEX_STATE_JSON:-'{"backend":"pg","config":{"schema_name":"site"}}'}
prod_src=${PROD_STATE_JSON:-'{"backend":"pg","config":{"schema_name":"prod"}}'}
work=$(mktemp -d "${TMPDIR:-/tmp}/apex-position.XXXXXX")
trap 'rm -rf "$work"' EXIT

warn() { echo "::warning::apex-position: $*" >&2; }

pull() { # <name> <source JSON>: the state document on stdout (may be empty); non-zero if unreadable
  local d=$work/$1 args=()
  mkdir -p "$d"
  printf 'terraform {\n  backend "%s" {}\n}\n' "$(jq -r .backend <<<"$2")" >"$d/backend.tf"
  while IFS= read -r kv; do args+=("-backend-config=$kv"); done < <(jq -r '.config | to_entries[] | "\(.key)=\(.value)"' <<<"$2")
  "$tofu_bin" -chdir="$d" init -input=false -no-color "${args[@]}" >"$d/init.log" 2>&1 || {
    cat "$d/init.log" >&2
    return 1
  }
  "$tofu_bin" -chdir="$d" state pull 2>"$d/pull.log" || {
    cat "$d/pull.log" >&2
    return 1
  }
}

exists() { # <state document>: a real state (not nothing, not the empty document of the pg backend)
  [[ -n $1 ]] && jq -e '(.lineage // "") != ""' >/dev/null 2>&1 <<<"$1"
}

# Pull both states concurrently to cut round-trip latency in half while keeping error handling identical.
pull apex "$apex_src" >"$work/apex.out" 2>"$work/apex.err" &
apex_pid=$!
pull prod "$prod_src" >"$work/prod.out" 2>"$work/prod.err" &
prod_pid=$!

apex_rc=0
wait "$apex_pid" || apex_rc=$?
prod_rc=0
wait "$prod_pid" || prod_rc=$?

# envs/apex-bridge's own state: needed by every apply of that root anyway, so a failure is fatal.
if ((apex_rc != 0)); then
  cat "$work/apex.err" >&2
  echo "apex-position: cannot read the envs/apex-bridge state" >&2
  exit 1
fi
[[ -s $work/apex.err ]] && cat "$work/apex.err" >&2
apex=$(cat "$work/apex.out")
apex_mode=pages
kept=''
if exists "$apex"; then
  apex_mode=$(jq -r 'if .outputs.apex_mode.value == "railway" then "railway" else "pages" end' <<<"$apex")
  kept=$(jq -c 'first(.resources[]? | select(.mode == "managed" and .module == "module.dns"
      and .type == "cloudflare_dns_record" and .name == "record")
    | .instances[]? | select(.index_key == "landing-verify") | .attributes
    | select((.content // "") != "") | {name: .name, value: .content}) // empty' <<<"$apex")
fi
effective=$requested
if [[ $requested == keep ]]; then effective=$apex_mode; fi

# Production: any problem only leaves it unread.
production=absent
web='{}'
if ((prod_rc != 0)); then
  cat "$work/prod.err" >&2
  production=unreadable
  warn "the production state could not be read; production is not used (pages still works, railway is refused)."
elif ! prod=$(cat "$work/prod.out") || ! exists "$prod"; then
  [[ -s $work/prod.err ]] && cat "$work/prod.err" >&2
  production=absent
elif ! jq -e '.outputs | type == "object"' >/dev/null 2>&1 <<<"$prod"; then
  production=unreadable
  warn "the production state is not a readable state document; production is not used."
elif ! jq -e '.outputs.web_domain.value | type == "object"' >/dev/null <<<"$prod"; then
  production=no-output
  warn "the production state has no web_domain output; production is not used (the TXT record is kept as last applied)."
elif ! jq -e --arg d "$apex_domain" '.outputs.web_domain.value
    | .domain == $d and ((.cname_target // "") | type == "string" and (gsub("\\s"; "") != ""))' >/dev/null <<<"$prod"; then
  production=invalid
  warn "the web_domain output of production is not for $apex_domain or has no CNAME target; production is not used."
else
  production=ok
  web=$(jq -c '.outputs.web_domain.value' <<<"$prod")
fi
production_state=''
if [[ $production == ok ]]; then production_state=$(jq -c . <<<"$prod_src"); fi

if ((export_mode)); then
  printf 'export TF_VAR_apex_mode=%q\n' "$effective"
  if [[ -n $production_state ]]; then
    printf 'export TF_VAR_production_state=%q\n' "$production_state"
  else
    echo 'unset TF_VAR_production_state'
  fi
  if [[ -n $kept ]]; then
    printf 'export TF_VAR_kept_verification=%q\n' "$kept"
  else
    echo 'unset TF_VAR_kept_verification'
  fi
  exit 0
fi

lines=$(
  printf 'apex_mode=%s\neffective_apex_mode=%s\nproduction=%s\n' "$apex_mode" "$effective" "$production"
  jq -r '"railway_target=\(.cname_target // "")", "verification_name=\(.verification_name // "")", "verification_value=\(.verification_value // "")"' <<<"$web"
  printf 'production_state=%s\nkept_verification=%s\n' "$production_state" "$kept"
)
printf '%s\n' "$lines"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then printf '%s\n' "$lines" >>"$GITHUB_OUTPUT"; fi
