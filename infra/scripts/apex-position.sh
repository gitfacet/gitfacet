#!/usr/bin/env bash
# apex-position.sh
# Read-only: prints the applied position of the apex and the production web custom domain, as
# KEY=value lines (also appended to $GITHUB_OUTPUT under GitHub Actions):
#   apex_mode=pages|railway        last applied position (envs/apex-bridge output; pages if absent)
#   railway_target=<host>          CNAME target of the production web domain (empty before prod)
#   verification_name=<name>       its _railway-verify record name, relative to the zone
#   verification_value=<value>     its _railway-verify record value
#   production_state=<json>        where envs/apex-bridge reads production (TF_VAR_production_state),
#                                  empty while production has no state
# Each state is read with `tofu state pull` in a throwaway root that only declares the backend (no
# provider to download), which, unlike terraform_remote_state, accepts a state that does not exist
# yet. Default sources: schemas "site" and "prod" of the state database (PG_CONN_STR);
# APEX_STATE_JSON and PROD_STATE_JSON ({"backend": …, "config": {…}}) override them (dry run).
set -euo pipefail

tofu_bin=${TOFU:-tofu}
apex_src=${APEX_STATE_JSON:-'{"backend":"pg","config":{"schema_name":"site"}}'}
prod_src=${PROD_STATE_JSON:-'{"backend":"pg","config":{"schema_name":"prod"}}'}
work=$(mktemp -d "${TMPDIR:-/tmp}/apex-position.XXXXXX")
trap 'rm -rf "$work"' EXIT

pull() { # <name> <source JSON>: the state as JSON on stdout, nothing if there is none
  local d=$work/$1 args=()
  mkdir -p "$d"
  printf 'terraform {\n  backend "%s" {}\n}\n' "$(jq -r .backend <<<"$2")" >"$d/backend.tf"
  while IFS= read -r kv; do args+=("-backend-config=$kv"); done < <(jq -r '.config | to_entries[] | "\(.key)=\(.value)"' <<<"$2")
  "$tofu_bin" -chdir="$d" init -input=false -no-color "${args[@]}" >"$d/init.log" 2>&1 || {
    cat "$d/init.log" >&2
    return 1
  }
  "$tofu_bin" -chdir="$d" state pull
}

apex=$(pull apex "$apex_src")
prod=$(pull prod "$prod_src")
web='{}'
production_state=''
if [[ -n $prod ]] && jq -e '.version' >/dev/null 2>&1 <<<"$prod"; then
  production_state=$(jq -c . <<<"$prod_src")
  web=$(jq -c '.outputs.web_domain.value // {}' <<<"$prod")
fi
lines=$(
  printf 'apex_mode=%s\n' "$( [[ -n $apex ]] && jq -r '.outputs.apex_mode.value // "pages"' <<<"$apex" || echo pages)"
  jq -r '"railway_target=\(.cname_target // "")", "verification_name=\(.verification_name // "")", "verification_value=\(.verification_value // "")"' <<<"$web"
  printf 'production_state=%s\n' "$production_state"
)
printf '%s\n' "$lines"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then printf '%s\n' "$lines" >>"$GITHUB_OUTPUT"; fi
