#!/usr/bin/env bash
# Hermetic multi-tenant harness (batch B, #15): isolation between two organizations in the SaaS
# image. Everything runs in Docker, with no internet access:
#
#   git client (host) -> gitfacet-saas gateway (image built with identity-dev)
#                          ├─ mock web control plane (interface I4, state mutated during test)
#                          └─ per-workspace josh-proxy -> local dual-repo upstream
#
# Upstream: gitfacet/e2e-tenant-a and gitfacet/e2e-tenant-b, each protected by its own token
# (A's token cannot read B). Users: alice (org A) and bob (org B), authenticating to the gateway
# in identity-dev mode with their fake OIDC IDs (user_alice, user_bob: the SaaS gateway only
# accepts `user_...` subjects).
#
# Scenarios M01 to M12 from docs/design/opus-work-packages.md §4.3.
#
# Usage: tests/e2e/run-multitenant-e2e.sh
#   MULTITENANT_IMAGE=... already built image (otherwise built with --build-arg
#                         CARGO_FEATURES=identity-dev from dist/Dockerfile.saas)
#   KEEP=1                keep containers on exit
# Exit: code 0 if all twelve scenarios pass. Gateway log:
# tests/e2e/.work/multitenant/gateway.log (check B-10: zero tokens).
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
MT_DIR="$HERE/multitenant"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
PHASE0_DIR="$HERE/../phase0"
PROJECT="${MT_PROJECT:-gitfacet-mt}"
WORK="${MT_WORK:-$HERE/.work/multitenant}"
GW="${PROJECT}-gateway"
IMAGE="${MULTITENANT_IMAGE:-}"
export MT_PROJECT="$PROJECT" MT_WORK="$WORK"

for bin in docker git curl python3; do
  command -v "$bin" >/dev/null 2>&1 || { echo "multitenant: $bin not found" >&2; exit 1; }
done

rm -rf "$WORK"
# shellcheck disable=SC1091
. "$HERE/lib/work_marker.sh"
case "$WORK" in
  "$HERE/.work"|"$HERE/.work"/*) ensure_e2e_work_marker "$HERE/.work" ;;
esac
mkdir -p "$WORK/auth" "$WORK/state" "$WORK/client"
WORK="$(cd "$WORK" && pwd)"
export MT_WORK="$WORK"
chmod 0777 "$WORK/state"

# Random synthetic values per run: gateway <-> web shared secret and installation tokens
# (ghs_ prefix like real tokens, so check B-10 is meaningful).
rand() { python3 -c 'import secrets; print(secrets.token_hex(12))'; }
MT_INTERNAL_SECRET="e2e-$(rand)$(rand)"
export MT_INTERNAL_SECRET
TOKEN_A1="ghs_e2eA1$(rand)"
TOKEN_A2="ghs_e2eA2$(rand)"
TOKEN_B1="ghs_e2eB1$(rand)"
export TOKEN_A1 TOKEN_A2 TOKEN_B1
WS_A="0a0a0a0a-0000-4000-8000-00000000000a"
WS_B="0b0b0b0b-0000-4000-8000-00000000000b"
REPO_A="gitfacet/e2e-tenant-a"
REPO_B="gitfacet/e2e-tenant-b"

# Isolated git client: no host configuration.
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL="$WORK/gitconfig"
export GIT_CEILING_DIRECTORIES="$WORK"
export GIT_TERMINAL_PROMPT=0
cat >"$GIT_CONFIG_GLOBAL" <<'EOF'
[init]
	defaultBranch = main
[advice]
	detachedHead = false
[core]
	hooksPath = /dev/null
[user]
	name = Multi-tenant harness
	email = e2e@example.test
EOF

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose -p "$PROJECT" \
    --env-file "$PHASE0_DIR/versions.env" --env-file "$HERE/versions.env" \
    -f "$MT_DIR/compose.yaml" "$@"
}

# ---------------------------------------------------------------------------- results
PASSED=""
FAILED=""
pass() { echo "  OK    $1: $2"; PASSED="$PASSED $1"; }
fail() { echo "  FAIL  $1: $2" >&2; FAILED="$FAILED $1"; }
die() { echo "multitenant: $*" >&2; exit 1; }

save_gateway_log() {
  if docker inspect "$GW" >/dev/null 2>&1; then
    {
      echo "===== gateway ($(docker inspect -f '{{.Config.Image}}' "$GW")) ====="
      docker logs "$GW" 2>&1
    } >>"$WORK/gateway.log"
  fi
}

# shellcheck disable=SC2329 # invoked by trap
cleanup() {
  save_gateway_log
  compose exec -T upstream cat /srv/www/access.log >"$WORK/upstream-access.log" 2>/dev/null || true
  if [ -z "${KEEP:-}" ]; then
    docker rm -f -v "$GW" >/dev/null 2>&1
    compose down -v -t 3 >/dev/null 2>&1
  fi
  [ -n "${SAMPLER_PID:-}" ] && kill "$SAMPLER_PID" 2>/dev/null
  [ -n "${LOOP_PID:-}" ] && kill "$LOOP_PID" 2>/dev/null
  return 0
}
trap cleanup EXIT

# Leftovers from a previous run (KEEP=1): their bind mounts point to a deleted directory.
docker rm -f -v "$GW" >/dev/null 2>&1
compose down -v -t 1 >/dev/null 2>&1

# ---------------------------------------------------------------------------- image
if [ -z "$IMAGE" ]; then
  IMAGE=gitfacet-saas:e2e
  echo "Building $IMAGE (identity-dev)..."
  docker build -q -f "$REPO_ROOT/dist/Dockerfile.saas" --build-arg CARGO_FEATURES=identity-dev \
    -t "$IMAGE" "$REPO_ROOT" >"$WORK/build.log" 2>&1 \
    || { tail -30 "$WORK/build.log" >&2; die "image build"; }
fi

# ---------------------------------------------------------------------------- control plane state
write_auth() { # write_auth <a|b|none> <token|empty>
  if [ -n "$2" ]; then
    printf 'x-access-token:%s\n' "$2" >"$WORK/auth/users-$1.tmp"
  else
    : >"$WORK/auth/users-$1.tmp"
  fi
  chmod 0644 "$WORK/auth/users-$1.tmp"
  mv "$WORK/auth/users-$1.tmp" "$WORK/auth/users-$1"
}
write_auth a "$TOKEN_A1"
write_auth b "$TOKEN_B1"
write_auth none ""

# state_py '<python code mutating dict s>'
state_py() {
  python3 -I - "$WORK/state/state.json" "$1" <<'PY'
import json, os, sys
path, code = sys.argv[1], sys.argv[2]
try:
    s = json.load(open(path))
except FileNotFoundError:
    s = {}
exec(code, {"s": s, "os": os})
tmp = path + ".tmp"
json.dump(s, open(tmp, "w"), indent=1)
os.chmod(tmp, 0o666)
os.replace(tmp, path)
PY
}
state_py "
s['health'] = True
s['members'] = {'user_alice': ['org-a'], 'user_bob': ['org-b']}
s['repos'] = {
  '$REPO_A': {'org': 'org-a', 'workspace_id': '$WS_A', 'slug': 'e2e-a', 'branch': 'main', 'token': os.environ['TOKEN_A1']},
  '$REPO_B': {'org': 'org-b', 'workspace_id': '$WS_B', 'slug': 'e2e-b', 'branch': 'main', 'token': os.environ['TOKEN_B1']},
}"
: >"$WORK/state/calls.log"
chmod 0666 "$WORK/state/calls.log"
calls_count() { wc -l <"$WORK/state/calls.log" | tr -d ' '; }

# ---------------------------------------------------------------------------- upstream & dataset
echo "Starting upstream and mock control plane ($PROJECT)..."
compose up -d --build --quiet-pull upstream control >"$WORK/compose-up.log" 2>&1 \
  || { cat "$WORK/compose-up.log" >&2; die "upstream startup"; }

up_exec() { compose exec -T -u lighttpd upstream "$@"; }
compose exec -T upstream sh -c 'mkdir -p /srv/gitfacet && chown lighttpd:lighttpd /srv/gitfacet' \
  || die "upstream preparation"

seed() { # seed <dir> <repo name> <user> <marker>
  local d="$1" name="$2" who="$3" mark="$4"
  rm -rf "$d"
  git init -q "$d"
  mkdir -p "$d/.org" "$d/docs" "$d/prive"
  # Distinct admin (user_root, the repository admin: admin in the root .permissions) and hidden
  # directory: user view is filtered, so josh writes objects on every clone and push (required for
  # M09 pack threshold).
  printf 'version: 2\nusers:\n  user_root:\n    email: root@example.test\n  %s:\n    email: %s@example.test\n' "$who" "$who" >"$d/.org/users.yaml"
  printf 'version: 2\ngrants:\n  %s: write\n  user_root: admin\n' "$who" >"$d/.permissions"
  printf 'version: 2\ninherit: false\ngrants:\n  user_root: admin\n' >"$d/prive/.permissions"
  printf 'Hidden %s\n' "$mark" >"$d/prive/cache.md"
  printf 'Repo %s %s\n' "$name" "$mark" >"$d/README.md"
  printf 'Notes %s\n' "$mark" >"$d/docs/notes.md"
  git -C "$d" add -A
  GIT_AUTHOR_DATE='2026-01-01T09:00:00Z' GIT_COMMITTER_DATE='2026-01-01T09:00:00Z' \
    git -C "$d" commit -q -m "init: $name"
  git -C "$d" bundle create "$d.bundle" main >/dev/null 2>&1
  compose exec -T upstream new-repo gitfacet "$name" >/dev/null || return 1
  up_exec sh -c "cat >/tmp/seed.bundle && git -C /srv/gitfacet/$name.git fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" \
    <"$d.bundle"
}
seed "$WORK/seed-a" e2e-tenant-a user_alice MARQUEUR-TENANT-A || die "dataset A"
seed "$WORK/seed-b" e2e-tenant-b user_bob MARQUEUR-TENANT-B || die "dataset B"
up_head() { up_exec git -C "/srv/gitfacet/$1.git" rev-parse refs/heads/main 2>/dev/null | tr -d '\r'; }

# Upstream rejects each repo with the other's token.
amont_code() { # amont_code <repo> <token>
  compose exec -T upstream sh -c "wget -q -S -O /dev/null --header='Authorization: Basic $(printf 'x-access-token:%s' "$2" | base64 | tr -d '\n')' 'http://127.0.0.1/gitfacet/$1.git/info/refs?service=git-upload-pack' 2>&1 | sed -n 's/^ *HTTP\/[0-9.]* \([0-9]*\).*/\1/p' | tail -1"
}
[ "$(amont_code e2e-tenant-a "$TOKEN_A1")" = 200 ] || die "upstream rejects A with A's token"
[ "$(amont_code e2e-tenant-b "$TOKEN_A1")" = 401 ] || die "upstream accepts B with A's token"
[ "$(amont_code e2e-tenant-a "$TOKEN_B1")" = 401 ] || die "upstream accepts A with B's token"
# Access log keeps only josh requests from this point on.
compose exec -T upstream sh -c ': >/srv/www/access.log'

# ---------------------------------------------------------------------------- gateway
GW_PORT=""
start_gateway() { # start_gateway <phase> [VAR=value...]
  local phase="$1" envs=() kv i
  shift
  for kv in "$@"; do envs+=(-e "$kv"); done
  save_gateway_log
  docker rm -f -v "$GW" >/dev/null 2>&1
  docker run -d --name "$GW" \
    --network "${PROJECT}_default" \
    -p 127.0.0.1::8080 \
    --cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID \
    --security-opt=no-new-privileges:true \
    --pids-limit 512 --memory 2g \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITFACET_CONTROL_URL=http://control:8080 -e GITFACET_CONTROL_ALLOW_HTTP=1 \
    -e INTERNAL_API_SECRET="$MT_INTERNAL_SECRET" \
    -e JOSH_REMOTE=http://upstream:80 \
    -e JOSH_POOL_DISK_HIGH_PCT=100 -e JOSH_POOL_DISK_LOW_PCT=99 -e JOSH_POOL_DISK_CRITICAL_PCT=100 \
    -e RUST_LOG=info,gitacl_gateway=debug -e NO_COLOR=1 \
    "${envs[@]}" \
    "$IMAGE" >/dev/null || die "gateway startup ($phase)"
  GW_PORT="$(docker port "$GW" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
  for i in $(seq 1 120); do
    if [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GW_PORT/ready")" = 200 ]; then
      echo "Gateway ready ($phase, port $GW_PORT)."
      return 0
    fi
    sleep 0.5
  done
  docker logs "$GW" 2>&1 | tail -30 >&2
  die "gateway not ready ($phase)"
}

josh_count() {
  docker exec -u 2001:2001 "$GW" sh -c 'n=0; for f in /proc/[0-9]*/comm; do [ "$(cat "$f" 2>/dev/null)" = josh-proxy ] && n=$((n+1)); done; echo $n' \
    | tr -d '\r'
}
# Zombie processes in container (unreaped orphans: tini must reap them).
zombies() {
  docker exec "$GW" sh -c 'n=0; for f in /proc/[0-9]*/stat; do s="$(cut -d" " -f3 "$f" 2>/dev/null)"; [ "$s" = Z ] && n=$((n+1)); done; echo $n' \
    | tr -d '\r'
}
# "comm uid" of every process in the container (proof of root privilege drop).
proc_uids() {
  docker exec -u 2001:2001 "$GW" sh -c 'for d in /proc/[0-9]*; do printf "%s %s\n" "$(cat "$d/comm" 2>/dev/null)" "$(awk "/^Uid:/ {print \$2}" "$d/status" 2>/dev/null)"; done' \
    | tr -d '\r'
}
packs() { # packs <workspace>: list packfiles in josh's internal repo
  docker exec -u 2001:2001 "$GW" sh -c "ls /cache/josh/$1/overlay/objects/pack 2>/dev/null | grep '\\.pack\$' || true" | tr -d '\r'
}
url() { # url <user> <repo>
  printf 'http://%s:dev@127.0.0.1:%s/%s.git' "$1" "$GW_PORT" "$2"
}
now_ms() { python3 -c 'import time; print(int(time.time() * 1000))'; }

RC=0
OUT=""
g() { OUT="$(git "$@" 2>&1)"; RC=$?; }
clone() { # clone <user> <repo> <dir>
  rm -rf "$3"
  g clone -q "$(url "$1" "$2")" "$3"
}

# probe <output prefix> <user|-> <path>: HTTP code; headers (without Date) and body
# in <prefix>.head and <prefix>.body.
probe() {
  local out="$1" who="$2" path="$3" code auth=()
  [ "$who" != - ] && auth=(-u "$who:dev")
  code="$(curl -sS --path-as-is ${auth[@]+"${auth[@]}"} -D "$out.rawhead" -o "$out.body" -w '%{http_code}' \
    "http://127.0.0.1:$GW_PORT$path")"
  tr -d '\r' <"$out.rawhead" | grep -vi '^date:' >"$out.head"
  echo "$code"
}

# ============================================================================ phase 1
echo
echo "Phase 1: JOSH_POOL_MAX_WORKERS=1, JOSH_POOL_IDLE_SECS=3, GITFACET_MEMBERSHIP_TTL_SECS=2"
start_gateway phase1 JOSH_POOL_MAX_WORKERS=1 JOSH_POOL_IDLE_SECS=3 GITFACET_MEMBERSHIP_TTL_SECS=2
P="$WORK/client"
proc_uids >"$WORK/proc-uids.txt"
echo "Gateway processes (name uid): $(grep -E '^(tini|gitfacet-saas) ' "$WORK/proc-uids.txt" | tr '\n' ' ')"
grep -qx 'gitfacet-saas 2001' "$WORK/proc-uids.txt" || die "gitfacet-saas is not running as UID 2001"
grep -qx 'tini 2001' "$WORK/proc-uids.txt" || die "tini is not running as UID 2001"
[ "$(docker exec -u 2001:2001 "$GW" cat /proc/1/comm | tr -d '\r')" = tini ] || die "tini is not PID 1"
if grep -q ' 0$' "$WORK/proc-uids.txt"; then die "root process in gateway: $(grep ' 0$' "$WORK/proc-uids.txt" | tr '\n' ' ')"; fi

# M03 — no credentials: identical 401s, zero control plane calls.
before="$(calls_count)"
c1="$(probe "$P/m03-a" - "/$REPO_A.git/info/refs?service=git-upload-pack")"
c2="$(probe "$P/m03-x" - "/gitfacet/does-not-exist.git/info/refs?service=git-upload-pack")"
if [ "$c1" = 401 ] && [ "$c2" = 401 ] && cmp -s "$P/m03-a.head" "$P/m03-x.head" \
  && cmp -s "$P/m03-a.body" "$P/m03-x.body" && [ "$(calls_count)" = "$before" ]; then
  pass M03 "identical 401s without credentials, zero control plane calls"
else
  fail M03 "codes $c1/$c2, calls $before -> $(calls_count)"
fi

# M04 — trap paths: 404, zero calls, zero josh processes started.
before="$(calls_count)"
m04_ok=1
for path in \
  "/$REPO_A.git@HEAD:/docs.git/info/refs?service=git-upload-pack" \
  "/$REPO_A.git:/docs.git/info/refs?service=git-upload-pack" \
  "/~/graphql/$REPO_A.git" \
  "/gitfacet/~/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/gitfacet/%2e%2e/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/gitfacet/../gitfacet/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/x/$REPO_A.git/info/refs?service=git-upload-pack" \
  "/x/y/$REPO_A.git/info/refs?service=git-upload-pack"; do
  code="$(probe "$P/m04" user_alice "$path")"
  if [ "$code" != 404 ]; then
    m04_ok=0
    echo "    $path -> $code" >&2
  fi
done
cache_entries="$(docker exec -u 2001:2001 "$GW" sh -c 'ls -A /cache/josh | wc -l' | tr -d ' \r')"
if [ "$m04_ok" = 1 ] && [ "$(calls_count)" = "$before" ] && [ "$(josh_count)" = 0 ] \
  && [ "$cache_entries" = 0 ]; then
  pass M04 "8 trap paths -> 404, zero calls, zero josh processes"
else
  fail M04 "calls $before -> $(calls_count), josh $(josh_count), cache $cache_entries"
fi

# M01 — alice clones A, bob clones B.
clone user_alice "$REPO_A" "$P/m01-a"; rc_a=$RC; out_a="$OUT"
clone user_bob "$REPO_B" "$P/m01-b"; rc_b=$RC; out_b="$OUT"
if [ "$rc_a" = 0 ] && [ "$rc_b" = 0 ] \
  && grep -q MARQUEUR-TENANT-A "$P/m01-a/README.md" && grep -q MARQUEUR-TENANT-B "$P/m01-b/README.md" \
  && ! grep -rq MARQUEUR-TENANT-B "$P/m01-a" && ! grep -rq MARQUEUR-TENANT-A "$P/m01-b"; then
  pass M01 "alice -> A and bob -> B, contents correct"
else
  fail M01 "codes $rc_a/$rc_b: $out_a $out_b"
fi

# M06 — upstream only saw each repo with its own credentials.
# lighttpd buffers access logs: wait for reads of both repos.
for _ in $(seq 1 40); do
  compose exec -T upstream cat /srv/www/access.log >"$WORK/upstream-m06.log"
  remote_reads="$(grep -v '^127\.0\.0\.1 ' "$WORK/upstream-m06.log")"
  grep -q 'e2e-tenant-a\.git.*" 200 ' <<<"$remote_reads" \
    && grep -q 'e2e-tenant-b\.git.*" 200 ' <<<"$remote_reads" \
    && break
  sleep 0.5
done
if python3 -I - "$WORK/upstream-m06.log" <<'PY'
import base64, os, re, sys
tokens = {"e2e-tenant-a": {os.environ["TOKEN_A1"], os.environ["TOKEN_A2"]},
          "e2e-tenant-b": {os.environ["TOKEN_B1"]}}
others = {"e2e-tenant-a": {os.environ["TOKEN_B1"]},
          "e2e-tenant-b": {os.environ["TOKEN_A1"], os.environ["TOKEN_A2"]}}
line_re = re.compile(r'"(?:GET|POST) /gitfacet/(e2e-tenant-[ab])\.git[^"]*" (\d+) auth=(.*)$')
ok = {"e2e-tenant-a": 0, "e2e-tenant-b": 0}
bad = []
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    # 127.0.0.1: harness self-checks before gateway (lighttpd buffers its log, truncation
    # doesn't always clear prior lines).
    if line.startswith("127.0.0.1 "):
        continue
    m = line_re.search(line.strip())
    if not m:
        continue
    repo, status, auth = m.group(1), int(m.group(2)), m.group(3).strip()
    password = ""
    if auth.startswith("Basic "):
        try:
            password = base64.b64decode(auth[6:]).decode().split(":", 1)[1]
        except Exception:
            password = "?"
    if password in others[repo]:
        bad.append("%s read with the other repo's token (%d)" % (repo, status))
    if 200 <= status < 300:
        if password not in tokens[repo]:
            bad.append("%s served (%d) without its own token" % (repo, status))
        ok[repo] += 1
for repo, n in ok.items():
    if n == 0:
        bad.append("%s never read" % repo)
for b in bad:
    print("    " + b, file=sys.stderr)
print("    successful reads: A=%d, B=%d" % (ok["e2e-tenant-a"], ok["e2e-tenant-b"]))
sys.exit(1 if bad else 0)
PY
then
  pass M06 "upstream log: each repo read only with its own credentials"
else
  fail M06 "cross-tenant credentials in upstream log"
fi

# M02 — alice requests B then a nonexistent repo: identical 404s.
c1="$(probe "$P/m02-b" user_alice "/$REPO_B.git/info/refs?service=git-upload-pack")"
c2="$(probe "$P/m02-x" user_alice "/gitfacet/does-not-exist.git/info/refs?service=git-upload-pack")"
g ls-remote "$(url user_alice "$REPO_B")"; rc_git=$RC
if [ "$c1" = 404 ] && [ "$c2" = 404 ] && cmp -s "$P/m02-b.head" "$P/m02-x.head" \
  && cmp -s "$P/m02-b.body" "$P/m02-x.body" && [ "$rc_git" != 0 ]; then
  pass M02 "identical 404s (status, headers, body) for B and a nonexistent repo"
else
  fail M02 "codes $c1/$c2"
  diff "$P/m02-b.head" "$P/m02-x.head" >&2
fi

# M05 — bob requests A's HEAD on B: denied, zero objects of A served.
head_a_up="$(up_head e2e-tenant-a)"
head_a_seen="$(git -C "$P/m01-a" rev-parse HEAD)"
m05_ok=1
for sha in "$head_a_up" "$head_a_seen"; do
  g -C "$P/m01-b" fetch -q origin "$sha"
  if [ "$RC" = 0 ] || git -C "$P/m01-b" cat-file -e "$sha" 2>/dev/null; then
    m05_ok=0
    echo "    $sha served to bob" >&2
  fi
done
# Through a file, not a pipe: with pipefail, `grep -q` exiting on the first match kills git by SIGPIPE
# and the leak would be reported as absent.
git -C "$P/m01-b" log --all -p >"$WORK/m05-history" || m05_ok=0
if [ "$m05_ok" = 1 ] && ! grep -aq MARQUEUR-TENANT-A "$WORK/m05-history"; then
  pass M05 "A's HEAD denied on B, zero objects of A in bob's clone"
else
  fail M05 "object of A served on B"
fi

# M07 — idle timeout: zero josh after 6s, directory preserved, subsequent clone succeeds.
sleep 6
n_josh="$(josh_count)"
n_zombies="$(zombies)"
if docker exec -u 2001:2001 "$GW" test -d "/cache/josh/$WS_A"; then dir_a=1; else dir_a=0; fi
clone user_alice "$REPO_A" "$P/m07-a"
if [ "$n_josh" = 0 ] && [ "$n_zombies" = 0 ] && [ "$dir_a" = 1 ] && [ "$RC" = 0 ] && grep -q MARQUEUR-TENANT-A "$P/m07-a/README.md"; then
  pass M07 "0 josh and 0 zombies after idle timeout, A's cache preserved, next clone succeeded"
else
  fail M07 "josh $n_josh, zombies $n_zombies, dir $dir_a, clone $RC: $OUT"
fi

# M08 — single worker slot: A, B, A; never more than one josh process.
: >"$WORK/m08-samples"
touch "$WORK/m08-run"
(
  while [ -e "$WORK/m08-run" ]; do
    josh_count >>"$WORK/m08-samples"
    sleep 0.2
  done
) &
SAMPLER_PID=$!
clone user_alice "$REPO_A" "$P/m08-a1"; r1=$RC
clone user_bob "$REPO_B" "$P/m08-b"; r2=$RC
clone user_alice "$REPO_A" "$P/m08-a2"; r3=$RC
rm -f "$WORK/m08-run"
wait "$SAMPLER_PID" 2>/dev/null
SAMPLER_PID=""
max_josh="$(sort -n "$WORK/m08-samples" | tail -1)"
if [ "$r1$r2$r3" = 000 ] && [ "${max_josh:-9}" -le 1 ]; then
  pass M08 "A, B, A succeeded; at most $max_josh josh at once ($(wc -l <"$WORK/m08-samples" | tr -d ' ') samples)"
else
  fail M08 "codes $r1/$r2/$r3, max $max_josh josh"
fi

# M10 — alice removed from org A: 404 within at most 3s.
c="$(probe "$P/m10" user_alice "/$REPO_A.git/info/refs?service=git-upload-pack")"
[ "$c" = 200 ] || echo "    before removal: $c" >&2
state_py "s['members']['user_alice'] = []"
t0="$(now_ms)"
elapsed=""
while :; do
  c="$(probe "$P/m10" user_alice "/$REPO_A.git/info/refs?service=git-upload-pack")"
  t="$(now_ms)"
  if [ "$c" = 404 ]; then elapsed=$((t - t0)); break; fi
  [ $((t - t0)) -gt 6000 ] && break
  sleep 0.2
done
state_py "s['members']['user_alice'] = ['org-a']"
if [ -n "$elapsed" ] && [ "$elapsed" -le 3000 ]; then
  pass M10 "404 for alice ${elapsed} ms after removal"
else
  fail M10 "still served after 6s (last code $c)"
fi
sleep 3 # negative cache entry expiry (TTL 2s)

# M11 — A's upstream credentials rotated: 502, then "refresh": true, then success.
clone user_alice "$REPO_A" "$P/m11-warm" # caches token A1 in gateway
write_auth a "$TOKEN_A2"
state_py "s['repos']['$REPO_A']['token'] = os.environ['TOKEN_A2']; s['repos']['$REPO_A']['cached_token'] = os.environ['TOKEN_A1']"
before="$(calls_count)"
g ls-remote "$(url user_alice "$REPO_A")"; rc1=$RC; out1="$OUT"
clone user_alice "$REPO_A" "$P/m11-a"; rc2=$RC; out2="$OUT"
refreshed="$(tail -n +"$((before + 1))" "$WORK/state/calls.log" \
  | python3 -I -c 'import json,sys; print(sum(1 for l in sys.stdin if json.loads(l).get("refresh") is True and json.loads(l).get("repo") == sys.argv[1]))' "$REPO_A")"
if [ "$rc1" != 0 ] && grep -q 502 <<<"$out1" && [ "${refreshed:-0}" -ge 1 ] && [ "$rc2" = 0 ]; then
  pass M11 "502 with stale token, then refresh=true request, then clone succeeded"
else
  fail M11 "1st op $rc1 ($out1), refresh=$refreshed, 2nd op $rc2 ($out2)"
fi

# ============================================================================ phase 2
echo
echo "Phase 2: JOSH_POOL_MAX_WORKERS=2, GITACL_REPACK_SOFT_PACKS=6"
start_gateway phase2 JOSH_POOL_MAX_WORKERS=2 GITACL_REPACK_SOFT_PACKS=6 GITFACET_MEMBERSHIP_TTL_SECS=2

# M09 — A fills up to threshold while bob clones B in a loop.
clone user_alice "$REPO_A" "$P/m09-a"; r_a=$RC
clone user_bob "$REPO_B" "$P/m09-b0"; r_b=$RC
[ "$r_a$r_b" = 00 ] || fail M09 "initial clones $r_a/$r_b: $OUT"
packs "$WS_B" >"$WORK/m09-b-before"
: >"$WORK/m09-bob"
touch "$WORK/m09-run"
(
  i=0
  while [ -e "$WORK/m09-run" ]; do
    i=$((i + 1))
    t0="$(now_ms)"
    if git clone -q "$(url user_bob "$REPO_B")" "$P/m09-b-$i" >/dev/null 2>&1; then rc=0; else rc=$?; fi
    echo "$rc $(($(now_ms) - t0))" >>"$WORK/m09-bob"
    rm -rf "$P/m09-b-$i"
  done
) &
LOOP_PID=$!
max_a=0
push_fail=0
repacked=0
for i in $(seq 1 14); do
  printf 'Write %s\n' "$i" >"$P/m09-a/docs/write-$i.md"
  git -C "$P/m09-a" add -A
  git -C "$P/m09-a" commit -q -m "write $i"
  if ! git -C "$P/m09-a" push -q origin HEAD:main >"$WORK/m09-push.log" 2>&1; then
    push_fail=$((push_fail + 1))
    cat "$WORK/m09-push.log" >&2
    g -C "$P/m09-a" pull -q --rebase origin main
  fi
  n="$(packs "$WS_A" | wc -l | tr -d ' ')"
  [ "$n" -gt "$max_a" ] && max_a=$n
  if docker logs "$GW" 2>&1 | grep -E 'josh pack repack|regroupement des paquets de josh' | grep "$WS_A" >/dev/null; then
    repacked=$((repacked + 1))
    [ "$repacked" -ge 2 ] && break
  fi
done
sleep 2
rm -f "$WORK/m09-run"
wait "$LOOP_PID" 2>/dev/null
LOOP_PID=""
final_a="$(packs "$WS_A" | wc -l | tr -d ' ')"
packs "$WS_B" >"$WORK/m09-b-after"
log_a="$(docker logs "$GW" 2>&1 | grep -E 'josh pack repack|regroupement des paquets de josh' | grep -c "$WS_A")"
log_b="$(docker logs "$GW" 2>&1 | grep -E 'josh pack repack|regroupement des paquets de josh' | grep -c "$WS_B")"
# First repack of A from logs: packs before and after (the harness does not always observe
# the peak, as repack starts immediately when the write reaches the threshold).
first_a="$(docker logs "$GW" 2>&1 | grep -E 'josh pack repack|regroupement des paquets de josh' | grep "$WS_A" | head -1)"
before_a="$(printf '%s' "$first_a" | sed -nE 's/.*packs_before=([0-9]+).*/\1/p')"
after_a="$(printf '%s' "$first_a" | sed -nE 's/.*packs_after=([0-9]+).*/\1/p')"
bob_runs="$(wc -l <"$WORK/m09-bob" | tr -d ' ')"
bob_fail="$(awk '$1 != 0' "$WORK/m09-bob" | wc -l | tr -d ' ')"
bob_max="$(awk '{ if ($2 > m) m = $2 } END { print m + 0 }' "$WORK/m09-bob")"
b_touched="$(comm -23 "$WORK/m09-b-before" "$WORK/m09-b-after" | wc -l | tr -d ' ')"
echo "    A: max observed $max_a packs, final $final_a, $log_a repack(s) (1st: ${before_a:-?} -> ${after_a:-?}); B: $bob_runs clones, $bob_fail failure(s), max ${bob_max} ms, $log_b repack(s)"
if [ "$push_fail" = 0 ] && [ "$log_a" -ge 1 ] && [ "$log_b" = 0 ] && [ "${before_a:-0}" -ge 6 ] \
  && [ "${after_a:-99}" -lt "${before_a:-0}" ] && [ "$final_a" -lt 6 ] && [ "$bob_runs" -ge 1 ] && [ "$bob_fail" = 0 ] \
  && [ "$bob_max" -lt 20000 ] && [ "$b_touched" = 0 ]; then
  pass M09 "repack of A only ($before_a -> $after_a packs), B never failed or stalled, B's packs intact"
else
  fail M09 "failed pushes $push_fail, log A=$log_a B=$log_b, A packs ${before_a:-?} -> ${after_a:-?} (final $final_a), bob $bob_fail/$bob_runs (max ${bob_max} ms), B packs removed $b_touched"
fi

# M12 — control plane stopped: /ready 503, uncached repo 503 (not 401 or 404).
compose stop -t 2 control >/dev/null 2>&1
r="$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GW_PORT/ready")"
c="$(probe "$P/m12" user_alice "/gitfacet/never-seen.git/info/refs?service=git-upload-pack")"
c_anon="$(probe "$P/m12-anon" - "/gitfacet/never-seen.git/info/refs?service=git-upload-pack")"
if [ "$r" = 503 ] && [ "$c" = 503 ] && [ "$c_anon" = 401 ]; then
  pass M12 "/ready 503 and uncached repo 503 when control plane is stopped"
else
  fail M12 "/ready $r, repo $c, anonymous $c_anon"
fi
compose start control >/dev/null 2>&1

# ---------------------------------------------------------------------------- summary
save_gateway_log
docker rm -f -v "$GW" >/dev/null 2>&1
leaks="$(grep -cE 'ghs_|Bearer [A-Za-z0-9]' "$WORK/gateway.log")"
echo
echo "Gateway log: $WORK/gateway.log ($(wc -l <"$WORK/gateway.log" | tr -d ' ') lines, $leaks token occurrence(s))"
[ "$leaks" = 0 ] || fail B10 "token found in gateway log"

expected="M01 M02 M03 M04 M05 M06 M07 M08 M09 M10 M11 M12"
missing=""
for m in $expected; do
  case " $PASSED " in *" $m "*) ;; *) missing="$missing $m" ;; esac
done
if [ -z "$FAILED" ] && [ -z "$missing" ]; then
  echo "Multi-tenant harness: M01 through M12 passed."
  exit 0
fi
echo "Multi-tenant harness: failures:${FAILED:- none}; not passed:${missing}" >&2
exit 1
