#!/bin/bash -p
set -euo pipefail
umask 077
ci_url=${GITFACET_CI_URL%/}
http=(curl -q -fsS --max-time 30 -H 'Content-Type: application/json' --data-binary @-)

# The Fly socket returns a JWT. Also accept the JSON token envelope.
raw=$(jq -nc --arg aud "${GITFACET_OIDC_AUDIENCE:-gitfacet-ci}" '{aud:$aud}' |
  "${http[@]}" --unix-socket "${FLY_API_SOCKET:-/.fly/api}" http://localhost/v1/tokens/oidc)
oidc=$(jq -Rer '. as $raw | try (fromjson | if type == "string" then . else .token // .value end) catch $raw' <<<"$raw")
# A fast boot can precede the commit of the machine id returned by Fly.
for attempt in 1 2 3 4 5; do
  if claim=$(printf '%s' "$oidc" | jq -Rsc --arg job "${GITFACET_JOB_ID}" '{job_id:$job,oidc_token:.}' |
    "${http[@]}" "$ci_url/api/internal/ci/claim"); then break; fi
  if [[ $attempt == 5 ]]; then exit 1; fi
  sleep 1
done
callback_token=$(jq -er '.callback_token' <<<"$claim")
conclusion=failure
output=
masks=("$callback_token" "$oidc")

# Called indirectly by the EXIT trap on every path after claim.
# shellcheck disable=SC2317
report() {
  local status=$?
  trap - EXIT
  set +e
  # NUL-delimited environment values never pass through argv or a log file.
  # Mask raw bytes before truncation, including a match crossing the size limit.
  local payload
  payload=$({ printf '%s\0' "${masks[@]}"; printf '%s' "$output"; } |
    python3 -I -c '
import base64, json, re, sys
*values, data = sys.stdin.buffer.read().split(b"\0")
lines = {line for value in values for line in value.splitlines() if line}
body = base64.b64decode(data)
limit = 1048576
# One pass avoids treating part of a redaction marker as a second secret.
pattern = re.compile(b"|".join(map(re.escape, sorted(lines, key=len, reverse=True))))
body = pattern.sub(b"[REDACTED]", body)
text = body.decode("utf-8", "replace").encode()[:limit].decode("utf-8", "ignore")
print(json.dumps(dict(conclusion=sys.argv[1], logs=text), ensure_ascii=False))
' "$conclusion") || payload='{"conclusion":"failure","logs":""}'
  printf '%s' "$payload" | "${http[@]}" -H @<(printf 'Authorization: Bearer %s\n' "$callback_token") \
    "$ci_url/api/internal/ci/callback" >/dev/null || exit 1
  exit "$status"
}
trap 'report' EXIT

token=$(jq -er '.token' <<<"$claim")
auth=$(printf 'gfct:%s' "$token" | base64 -w0)
masks+=("$token" "$auth")
clone_url=$(jq -er '.clone_url' <<<"$claim")
timeout_minutes=$(jq -er '.timeout_minutes | select(. >= 1 and . <= 60)' <<<"$claim")
commands=$(jq -er '.commands_b64' <<<"$claim" | base64 --decode)
declare -A allowed=()
while IFS= read -r name; do
  [[ $name =~ ^[A-Z][A-Z0-9_]{0,63}$ ]] || exit 1
  allowed["$name"]=1
  masks+=("${!name-}")
done < <(jq -r '.allowlist_json[]' <<<"$claim")
unset claim token raw oidc

# GitFacet's single-use token pins HEAD to the service facet for head_sha.
# Its filtered commit can have a different object id than the upstream commit.
git init -q source
cd source
git -c http.extraHeader="Authorization: Basic ${auth}" fetch -q --depth=1 "$clone_url" HEAD
git checkout -q --detach FETCH_HEAD
unset auth GITFACET_TOKEN CALLBACK_TOKEN
while IFS= read -r name; do
  case "$name" in PATH|HOME|PWD|SHLVL) continue ;; esac
  if [[ ! ${allowed[$name]+yes} ]]; then unset "$name"; fi
done < <(compgen -e)

# Drain excess output so a full buffer cannot SIGPIPE a successful job.
set +e
output=$(timeout --kill-after=5s "${timeout_minutes}m" bash -euo pipefail -c "$commands" 2>&1 |
  { head -c 2097152 | base64 -w0; cat >/dev/null; })
status=$?
case $status in
  0) conclusion=success ;;
  124|137) conclusion=timed_out ;;
esac
exit "$status"
