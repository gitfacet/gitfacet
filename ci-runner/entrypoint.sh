#!/bin/bash -p
set -euo pipefail
umask 077
# The runtime may start this script without them, and the job's tools need both.
export PATH="${PATH:-/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}"
if [[ -z "${HOME:-}" ]]; then HOME=$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f6) || HOME=; fi
export HOME="${HOME:-/home/runner}"
ci_url=${GITFACET_CI_URL%/}
http=(curl -q -fsS --max-time 30 -H 'Content-Type: application/json' --data-binary @-)

# On a Fly Machine the socket is root:root 0755, and connecting to it takes write access.
# Only this request runs as root. sudo resets the environment, so it gets none of the job's secrets.
fly_socket=${FLY_API_SOCKET:-/.fly/api}
fly_http=("${http[@]}")
if [[ -S $fly_socket && ! -w $fly_socket ]]; then fly_http=(sudo -n "${http[@]}"); fi
# The Fly socket returns a JWT. Also accept the JSON token envelope.
raw=$(jq -nc --arg aud "${GITFACET_OIDC_AUDIENCE:-gitfacet-ci}" '{aud:$aud}' |
  "${fly_http[@]}" --unix-socket "$fly_socket" http://localhost/v1/tokens/oidc)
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
id_token=$(jq -r '.id_token // empty' <<<"$claim")
masks=("$callback_token" "$oidc" "$id_token")

# Called indirectly by the EXIT trap on every path after claim.
# shellcheck disable=SC2317
report() {
  local status=$?
  trap - EXIT
  set +e
  local payload
  if [[ -n "${tmp_out-}" ]]; then rm -f -- "$tmp_out"; fi
  payload=$(printf '%s' "$output" |
    python3 -I -c '
import base64, json, sys
body = base64.b64decode(sys.stdin.buffer.read())
text = body.decode("utf-8", "replace").encode()[:1048576].decode("utf-8", "ignore")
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
# Applied to the job's shell only, never to this script. GITFACET_ID_TOKEN comes last and wins.
# Tools that a job installs without sudo go to ~/.local/bin, first on its PATH and absent from this
# script's, so that they do not shadow by accident the commands that mask and report below. This is not
# isolation: a job can replace those commands with sudo. The single-use microVM is the boundary (ADR-026).
job_env=("PATH=$HOME/.local/bin:$PATH")
while read -r name value; do
  [[ $name =~ ^[A-Z][A-Z0-9_]{0,63}$ && $name != GITFACET_* && ! ${allowed[$name]+yes} ]] || exit 1
  # The trailing dot keeps final newlines, which a command substitution would drop.
  value=$(printf '%s' "$value" | base64 --decode; printf .)
  job_env+=("$name=${value%.}")
done < <(jq -r '(.env // {}) | to_entries[] | "\(.key) \(.value | @base64)"' <<<"$claim")
if [[ -n $id_token ]]; then job_env+=("GITFACET_ID_TOKEN=$id_token"); fi
unset claim token raw oidc id_token value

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

# Stream-redact raw output before any byte limit, keeping a sliding raw tail
# overlap so no secret straddling a chunk or 1 MiB boundary can leak, and
# draining excess output so a verbose job never fails with SIGPIPE.
# The job ends with its shell, not with the last process that holds its output: `npm start &` would
# otherwise keep it running forever. Python sets LC_CTYPE in the C locale, hence `env -u`.
set +e
tmp_out=$(mktemp)
python3 -I -c '
import base64, os, re, select, signal, subprocess, sys, time
with os.fdopen(3, "rb") as mf:
    values = mf.read().split(b"\0")
lines = {line for value in values for line in value.splitlines() if line}
max_len = max((len(line) for line in lines), default=0)
pattern = re.compile(b"|".join(map(re.escape, sorted(lines, key=len, reverse=True)))) if lines else None
limit = 1048576
out = bytearray()
buf = b""
keep = max(0, max_len - 1)
# The timeout command makes itself the leader of a process group, which holds the whole job.
job = subprocess.Popen(sys.argv[1:], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
pipe = job.stdout.fileno()
deadline = None

def read_block() -> bytes:
    # A full block, or less at the end of the output. Once the shell has exited, what still holds the
    # output has 2 s to finish: long enough for a filter such as exec > >(tee log) to flush.
    global deadline
    block = b""
    while len(block) < 65536 and (deadline is None or time.monotonic() < deadline):
        if select.select([pipe], [], [], 0.1)[0]:
            data = os.read(pipe, 65536 - len(block))
            if not data:
                break
            block += data
        if deadline is None and job.poll() is not None:
            deadline = time.monotonic() + 2
    return block

def emit(data: bytes) -> None:
    if len(out) < limit and data:
        out.extend(data[: limit - len(out)])

while True:
    chunk = read_block()
    if not chunk:
        break
    if len(out) >= limit:
        continue
    buf += chunk
    if pattern is None:
        emit(buf)
        buf = b""
        continue
    # A match in the last keep bytes may be the prefix of a longer secret that the next block completes.
    # Only before them does the longest-first pattern see every secret whole.
    safe = len(buf) - keep
    pos = 0
    for match in pattern.finditer(buf):
        if match.start() >= safe:
            break
        emit(buf[pos:match.start()])
        emit(b"[REDACTED]")
        pos = match.end()
    if pos < safe:
        emit(buf[pos:safe])
    buf = buf[max(pos, safe):]

if buf and len(out) < limit:
    emit(pattern.sub(b"[REDACTED]", buf) if pattern is not None else buf)
sys.stdout.buffer.write(base64.b64encode(bytes(out)))
status = job.wait()
# Kill what the job left in its group. A process that left the group, or that runs as root through
# sudo, goes away with the machine.
try:
    os.killpg(job.pid, signal.SIGKILL)
except (ProcessLookupError, PermissionError):
    pass
sys.exit(status if status >= 0 else 128 - status)
' timeout --kill-after=5s "${timeout_minutes}m" env -u LC_CTYPE "${job_env[@]}" bash -euo pipefail -c "$commands" \
  3< <(printf '%s\0' "${masks[@]}") >"$tmp_out"
status=$?
output=$(cat "$tmp_out")
rm -f -- "$tmp_out"
tmp_out=
case $status in
  0) conclusion=success ;;
  124|137) conclusion=timed_out ;;
esac
exit "$status"
