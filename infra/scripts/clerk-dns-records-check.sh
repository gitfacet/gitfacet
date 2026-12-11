#!/usr/bin/env bash
# clerk-dns-records-check.sh
# Fails early when the CLERK_DNS_RECORDS repository variable cannot create the Clerk DNS records:
# unset, empty, "{}", not a JSON object, or an entry without a name, type and data. Without this
# check, `tofu apply -target=module.dns_clerk` creates nothing and the issuer wait fails five
# minutes later as if the records were in place.
# Exit 0 when usable, 1 otherwise. Prints only the record names, never the whole value.
set -euo pipefail
records=${CLERK_DNS_RECORDS:-}
fail() {
  local msg="CLERK_DNS_RECORDS $1. Publish it with bash infra/bootstrap/clerk-instance.sh apply <env> (it writes the Clerk DNS records of the instance to the GitHub environment), as a JSON object {\"<key>\": {\"name\": ..., \"type\": \"CNAME\", \"data\": ...}}; see infra/README.md."
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then
    echo "::error title=Clerk DNS records missing::$msg"
  else
    echo "clerk-dns-records-check: $msg" >&2
  fi
  exit 1
}
[[ -n ${records//[[:space:]]/} ]] || fail "is empty"
jq -e 'type == "object"' >/dev/null 2>&1 <<<"$records" || fail "is not a JSON object"
jq -e 'length > 0' >/dev/null <<<"$records" || fail "is an empty object ({}), so no record would be created"
jq -e 'all(.[]; type == "object" and all(.name, .type, .data; type == "string" and length > 0))' \
  >/dev/null <<<"$records" || fail "has an entry without a non-empty name, type and data"
echo "clerk-dns-records-check: $(jq 'length' <<<"$records") record(s): $(jq -r '[.[].name] | join(", ")' <<<"$records")"
