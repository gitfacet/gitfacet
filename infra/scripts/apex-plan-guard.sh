#!/usr/bin/env bash
# apex-plan-guard.sh <plan.json>
# Guard between plan and apply for envs/apex-bridge (infra-ci.yml, apply-apex-bridge).
# <plan.json> is the output of `tofu show -json <plan file>`. Fails closed: anything it does not
# recognise is refused (exit 1, reasons on stderr). Accepted, and nothing else:
# - no-op on any resource, and reads of data sources;
# - the apex record module.dns.cloudflare_dns_record.record["landing-route"]: update in place only,
#   same name, type CNAME, proxied;
# - the apex update must keep a non-empty target;
# - the ownership record module.dns.cloudflare_dns_record.record["landing-verify"]: create or
#   update, type TXT, named _railway-verify (same name on update), non-empty value;
# - the zone setting module.edge.cloudflare_zone_setting.this["ssl"]: create or update to "full".
# Refused: an unreadable document (empty, not a plan, no resource_changes array), an errored plan
# (anything but errored absent or false), a malformed entry (no change object, actions not a list),
# any other action (delete, replace, forget, …), any change to another resource, and any import of
# a resource outside the list (even as a no-op).
# Exit 0 prints the accepted changes, one per line.
set -euo pipefail

if (($# != 1)) || [[ ! -r $1 ]]; then
  echo "usage: apex-plan-guard.sh <plan.json>" >&2
  exit 64
fi

refuse() {
  echo "apex-plan-guard: plan refused, nothing applied:" >&2
  printf '  %s\n' "$@" >&2
  exit 1
}

if ! jq -e 'type == "object" and (.format_version | type == "string")
    and (.resource_changes | type == "array") and (.errored == null or .errored == false)' >/dev/null 2>&1 <"$1"; then
  refuse "$1 is not a complete plan (tofu show -json): format_version, resource_changes array, errored absent or false"
fi

route='module.dns.cloudflare_dns_record.record["landing-route"]'
verify='module.dns.cloudflare_dns_record.record["landing-verify"]'
ssl='module.edge.cloudflare_zone_setting.this["ssl"]'

refused=$(jq -r --arg route "$route" --arg verify "$verify" --arg ssl "$ssl" '
  def text: type == "string" and length > 0;
  def why:
    if type != "object" then "refused (not a resource change object)"
    elif (.address | type) != "string" then "refused (no address)"
    elif (.change | type) != "object" then "refused (no change object)"
    elif (.change.actions | type) != "array" or (.change.actions | length) == 0
      or (.change.actions | all(type == "string") | not) then "refused (actions is not a list of names)"
    elif .change.importing != null and (.address | IN($route, $verify, $ssl) | not) then
      "\(.change.actions | join("+")) refused (import outside the allow-list)"
    else
      .change as $c | ($c.actions | join("+")) as $a |
      if $c.actions == ["no-op"] then empty
      elif $c.actions == ["read"] and .mode == "data" then empty
      elif ($c.actions != ["create"] and $c.actions != ["update"]) then "\($a) refused (only create or update)"
      elif .address == $route then
        if $c.actions != ["update"] then "\($a) refused (the apex record is only updated in place)"
        elif ($c.before.name // null) != ($c.after.name // null) then "update refused (name changes)"
        elif $c.after.type != "CNAME" then "update refused (type is not CNAME)"
        elif $c.after.proxied != true then "update refused (not proxied)"
        elif ($c.after.content | text | not) then "update refused (empty target)"
        else empty end
      elif .address == $verify then
        if $c.after.type != "TXT" then "\($a) refused (type is not TXT)"
        elif ($c.after.name | text | not) or ($c.after.name | test("^_railway-verify(\\.|$)") | not) then
          "\($a) refused (name is not _railway-verify)"
        elif $c.actions == ["update"] and ($c.before.name // null) != $c.after.name then "update refused (name changes)"
        elif ($c.after.content | text | not) then "\($a) refused (empty value)"
        else empty end
      elif .address == $ssl then
        if $c.after.value != "full" then "\($a) refused (SSL mode \($c.after.value | tostring), only full)"
        else empty end
      else "\($a) refused (outside the allow-list)" end
    end;
  .resource_changes[] | . as $r | why
  | "\($r | if type == "object" and (.address | type) == "string" then .address else "?" end): \(.)"' "$1")
if [[ -n $refused ]]; then
  echo "apex-plan-guard: plan refused, nothing applied:" >&2
  printf '  %s\n' "${refused//$'\n'/$'\n'  }" >&2
  exit 1
fi
jq -r '.resource_changes[] | select(.change.actions != ["no-op"] and .change.actions != ["read"])
  | "\(.address): \(.change.actions | join("+"))"' "$1"
