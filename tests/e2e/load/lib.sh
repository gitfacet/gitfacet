# shellcheck shell=bash
# Load and robustness suite (tests/e2e/run-load.sh): harness helpers.
#
#   git client -> [client relay] -> gateway (dist image) -> FacetEngine -> upstream relay -> upstream
#
# Reuses tests/e2e/core/lib.sh (git client isolation, upstream helpers, clone/put/commit/push)
# with this suite's Docker project. Gateways run the distributable image (dist/, production
# entrypoint) in `IDENTITY_PROVIDER=dev`; the upstream relay (relay.py) injects latency and write
# faults and counts what FacetEngine asks of the upstream. Compatible with bash 3.2 (macOS).

LOAD_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export GITACL_CORE_PROJECT="${GITACL_LOAD_PROJECT:-gitacl-load}"
export CORE_WORK="${LOAD_WORK:-$(cd "$LOAD_DIR/.." && pwd)/.work/load}"
# shellcheck disable=SC1091
. "$LOAD_DIR/../core/lib.sh"
# shellcheck disable=SC1091
. "$LOAD_DIR/stores.sh"

PROFILE="${LOAD_PROFILE:-small}"
case "$PROFILE" in small | large) ;; *) echo "LOAD_PROFILE must be small or large" >&2; exit 2 ;; esac
GW_CONT="${PROJECT}-gw"
CLIENT_RELAY="${PROJECT}-client-relay"
NET="${PROJECT}_default"
# Upstream latency per HTTP request that reproduces the stress-tested instance in front of GitHub
# (Dec 11, 2026): 2.0 s per no-op git command, 31 commands per minute (calibrated with A1 / B1).
GITHUB_LATENCY_MS="${LOAD_GITHUB_LATENCY_MS:-150}"
# Gateway container: tmpfs like Railway (no persistent disk) for small, a volume for large.
if [ "$PROFILE" = large ]; then
  GW_MEM="${LOAD_GW_MEMORY:-6g}"
else
  GW_MEM="${LOAD_GW_MEMORY:-2g}"
fi

# Suite compose project (overrides core/lib.sh's: same `upstream` service and repository path).
compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose -p "$PROJECT" \
    --env-file "$PHASE0_DIR/versions.env" --env-file "$LOAD_DIR/versions.env" \
    -f "$LOAD_DIR/compose.yaml" "$@"
}

now() { perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }
since() { perl -e 'printf "%.2f\n", $ARGV[1] - $ARGV[0]' "$1" "$(now)"; }
# fcmp <a> <op> <b>: float comparison (op: lt le gt ge).
fcmp() { perl -e '%o=(lt=>sub{$_[0]<$_[1]},le=>sub{$_[0]<=$_[1]},gt=>sub{$_[0]>$_[1]},ge=>sub{$_[0]>=$_[1]}); exit($o{$ARGV[1]}->($ARGV[0],$ARGV[2]) ? 0 : 1)' "$1" "$2" "$3"; }
calc() { perl -e "printf '%.2f', $1"; }
# stat_of <p50|p95|max|min|median> <values...>
stat_of() {
  local what="$1"; shift
  perl -e 'my $w=shift; my @v=sort {$a<=>$b} @ARGV; exit 1 unless @v;
    my %f=(min=>sub{$v[0]}, max=>sub{$v[-1]}, p50=>sub{$v[int((@v-1)*0.5+0.5)]},
      median=>sub{$v[int((@v-1)*0.5+0.5)]}, p95=>sub{$v[int((@v-1)*0.95+0.5)]},
      p99=>sub{$v[int((@v-1)*0.99+0.5)]});
    printf "%.2f", $f{$w}->()' "$what" "$@"
}

# ---------------------------------------------------------------------------
# Results: each test reports reasons (stable tokens) and measures.
# ---------------------------------------------------------------------------
REASONS=""
fail_reason() { # fail_reason <reason token> <message> [details]
  case " $REASONS " in *" $1 "*) ;; *) REASONS="${REASONS:+$REASONS }$1" ;; esac
  echo "    FAIL[$1]: $2" >&2
  [ -n "${3:-}" ] && printf '%s\n' "$3" | sed 's/^/      | /' | sed -n '1,12p' >&2
  return 0
}
measure() { # measure <key> <value> [unit]
  echo "    MEASURE $1=$2${3:+ $3}"
  printf '%s\t%s\t%s\t%s\n' "$SC" "$1" "$2" "${3:-}" >>"$WORK/measures.tsv"
}
note() { echo "    $*"; }

# ---------------------------------------------------------------------------
# Relays (control API published on 127.0.0.1).
# ---------------------------------------------------------------------------
relay_base() { # relay_base <upstream|facet-engine|client>
  local svc port
  case "$1" in
    upstream) svc=upstream-relay ;;
    facet-engine) svc=upstream-relay ;;
    client) port="$(docker port "$CLIENT_RELAY" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | sed -n '1p')"; echo "http://127.0.0.1:$port"; return ;;
  esac
  port="$(compose port "$svc" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p')"
  echo "http://127.0.0.1:$port"
}
relay_reset() { curl -fsS -m 10 -X POST "$(relay_base "$1")/__relay/reset" >/dev/null; }
relay_config() { curl -fsS -m 10 -X POST "$(relay_base "$1")/__relay/config" -d "$2" >/dev/null; }
relay_clean() { # relay_clean <relay>: no latency, no fault, counters reset
  relay_config "$1" '{"latency_ms":0,"latency_ms_by_kind":{},"hold_receive_pack_s":0,"drop_receive_pack":false,"fault_count":-1,"delay_before_receive_pack_s":0,"delay_before_info_refs_receive_s":0}'
  relay_reset "$1"
}
# m <relay> <metric> [arg]: metric from the relay (metrics.py).
m() { python3 "$LOAD_DIR/metrics.py" "$(relay_base "$1")" "$2" "${3:-}"; }

# ---------------------------------------------------------------------------
# Dataset: synthetic repository (gen-repo.py), generated once per profile, reloaded upstream.
# ---------------------------------------------------------------------------
DATA="$WORK/data-$PROFILE"
dataset_build() {
  # GEN_FORMAT: the cached dataset must match gen-repo.py's current rules (ADR-019: root admin).
  if [ ! -s "$DATA/seed.bundle" ] || [ ! -s "$DATA/profile.env" ] || ! grep -qx 'GEN_FORMAT=2' "$DATA/profile.env"; then
    echo "Generating the $PROFILE synthetic repository…"
    python3 "$LOAD_DIR/gen-repo.py" --profile "$PROFILE" --out "$DATA" || return 1
  fi
  # shellcheck disable=SC1091
  . "$DATA/profile.env"
}
# dataset_load: upstream repository reset to the synthetic dataset.
dataset_load() {
  up_exec new-repo private depot >/dev/null 2>&1 || compose exec -T upstream new-repo private depot >/dev/null
  up_exec sh -c "cat >/tmp/seed.bundle && git -C $REPO_PATH fetch -q /tmp/seed.bundle '+main:refs/heads/main'" \
    <"$DATA/seed.bundle" || return 1
  BASE="$(up_head)"
}
# Folders of the manifest: owned_by <id>, read_by <id>, visible_to <id> (owned or read),
# marker_of <folder>.
owned_by() { awk -F'\t' -v u="$1" '$2 == u {print $1}' "$DATA/manifest.tsv"; }
visible_to() {
  awk -F'\t' -v u="$1" '$2 == u || $3 == u || $5 ~ ("(^|,)" u "(,|$)") {print $1}' "$DATA/manifest.tsv"
  if [ "$1" = wide ]; then awk -F'\t' '$1 ~ /^bulk-/ {print $1}' "$DATA/bulk.tsv"; fi
  return 0
}
marker_of() { awk -F'\t' -v f="$1" '$1 == f {print $4}' "$DATA/manifest.tsv"; }
first_owned() { owned_by "$1" | sed -n '1p'; }

# ---------------------------------------------------------------------------
# Gateway: distributable image, all-in-one (production) or composed (in front of upstream-relay).
# ---------------------------------------------------------------------------
GW=""; URL=""
# gw_start <aio|composed> [VAR=value…]: fresh container (cold facet-engine), waits for /ready.
gw_start() {
  local mode="$1"; shift
  local envs=() kv tmp
  gw_stop
  envs=(-e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 -e GITACL_REPO=private/depot
    -e UPSTREAM_BACKEND=local-git -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=jeton-de-service-amont
    -e GITACL_PUSHES_PER_MINUTE=600)
  if [ "$mode" = composed ]; then
    envs+=(-e GITACL_CACHE_DIR=/tmp/git-acl -e GITACL_STATE_DIR=/tmp/git-acl -e GITACL_UPSTREAM_URL=http://upstream-relay:8080)
  else
    envs+=(-e GITACL_CACHE_DIR=/tmp/git-acl -e GITACL_STATE_DIR=/tmp/git-acl -e GITACL_UPSTREAM_URL=http://upstream-relay:8080)
  fi
  for kv in "$@"; do envs+=(-e "$kv"); done
  if [ "$PROFILE" = large ]; then
    docker volume rm -f "$GW_CONT-tmp" >/dev/null 2>&1
    tmp=(-v "$GW_CONT-tmp:/tmp")
  else
    tmp=(--tmpfs "/tmp:rw,noexec,nosuid,nodev,size=3g,uid=2001,gid=2001,mode=0700")
  fi
  docker run -d --name "$GW_CONT" --label gitfacet.load.gateway=true --read-only "${tmp[@]}" \
    --cap-drop=ALL --security-opt=no-new-privileges:true --user 2001:2001 \
    --pids-limit 512 --memory "$GW_MEM" --network "$NET" -p 127.0.0.1::8080 \
    "${envs[@]}" "$IMAGE" >/dev/null || return 1
  if [ -n "${LOAD_RESOURCE_REPORT:-}" ] && [ -x "$REPO_ROOT/tests/facet-engine/resource-report.sh" ]; then
    bash "$REPO_ROOT/tests/facet-engine/resource-report.sh" "$LOAD_RESOURCE_REPORT" || :
  fi
  gw_url
  gw_wait_ready "${GW_READY_TIMEOUT:-120}"
}
gw_url() {
  local port
  port="$(docker port "$GW_CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | sed -n '1p')"
  GW="http://127.0.0.1:$port"
  URL="$GW/private/depot.git"
}
# gw_wait_ready <seconds>: READY_AFTER = seconds until /ready answered 200.
READY_AFTER=""
gw_wait_ready() {
  local limit="$1" t0 code
  t0="$(now)"
  while fcmp "$(since "$t0")" lt "$limit"; do
    code="$(curl -s -o /dev/null -m 5 -w '%{http_code}' "$GW/ready" 2>/dev/null)"
    if [ "$code" = 200 ]; then READY_AFTER="$(since "$t0")"; return 0; fi
    sleep 0.5
  done
  echo "gateway not ready after ${limit}s:" >&2
  docker logs "$GW_CONT" 2>&1 | tail -15 >&2
  return 1
}
gw_logs() { docker logs "$GW_CONT" 2>&1; }
gw_stop() {
  if docker inspect "$GW_CONT" >/dev/null 2>&1; then
    docker logs "$GW_CONT" >"$WORK/gw-${SC:-x}.log" 2>&1
    docker rm -f "$GW_CONT" >/dev/null 2>&1
  fi
  docker rm -f "$CLIENT_RELAY" >/dev/null 2>&1
  return 0
}
# client_relay_start: relay between the git client and the gateway (CURL = its repo URL).
CURL=""
client_relay_start() {
  docker rm -f "$CLIENT_RELAY" >/dev/null 2>&1
  docker run -d --name "$CLIENT_RELAY" --read-only --cap-drop=ALL --network "$NET" -p 127.0.0.1::8080 \
    "${PROJECT}-relay:local" "http://$GW_CONT:8080" 0.0.0.0:8080 >/dev/null || return 1
  local i
  for i in $(seq 1 50); do
    curl -fs -m 2 "$(relay_base client)/__relay/stats" >/dev/null 2>&1 && break
    sleep 0.2
  done
  CURL="$(relay_base client)/private/depot.git"
}
# mem_sampler_start / mem_sampler_stop: peak container memory (MiB) while sampling.
MEM_PID=""
mem_sampler_start() {
  : >"$WORK/mem.samples"
  ( while :; do docker stats --no-stream --format '{{.MemUsage}}' "$GW_CONT" 2>/dev/null \
      | awk '{print $1}' >>"$WORK/mem.samples"; sleep 1; done ) &
  MEM_PID=$!
}
mem_sampler_stop() { # prints peak MiB
  [ -n "$MEM_PID" ] && kill "$MEM_PID" 2>/dev/null && wait "$MEM_PID" 2>/dev/null
  MEM_PID=""
  perl -ne 'chomp; if (/^([\d.]+)\s*([KMGT]i?B)$/) { my %u=(KiB=>1/1024,MiB=>1,GiB=>1024,TiB=>1048576,KB=>1/1024,MB=>1,GB=>1024,B=>1/1048576);
    my $v=$1*($u{$2}//1); $m=$v if $v>$m } END { printf "%.0f", $m//0 }' "$WORK/mem.samples"
}

# ---------------------------------------------------------------------------
# Git clients that can run concurrently (no shared globals): results in files.
# ---------------------------------------------------------------------------
basic_of() { printf '%s:%s' "$1" "$1" | base64 | tr -d '\r\n'; }
# gx <identity> <git args…>: authenticated git, output on stdout/stderr.
gx() {
  local user="$1"; shift
  git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(basic_of "$user")" \
    -c http.lowSpeedLimit=1 -c http.lowSpeedTime=600 "$@"
}
# timed <result file> <cmd…>: runs cmd, writes "rc seconds start end" to the result file and
# the output to <result file>.out.
timed() {
  local res="$1" t0 rc; shift
  t0="$(now)"
  "$@" >"$res.out" 2>&1; rc=$?
  echo "$rc $(since "$t0") $t0 $(now)" >"$res"
  return $rc
}
res_rc() { awk '{print $1}' "$1"; }
res_secs() { awk '{print $2}' "$1"; }
# work_clone <identity> <dir> [url]: clone configured with the identity the gateway records, so that
# commit ids survive the push.
work_clone() {
  local dir; dir="$(D "$2")"; rm -rf "$dir"; mkdir -p "$(dirname "$dir")"
  gx "$1" clone -q "${3:-$URL}" "$dir" >"$dir.clone.log" 2>&1 || { cat "$dir.clone.log" >&2; return 1; }
  git -C "$dir" config user.name "$1"
  git -C "$dir" config user.email "$1@users.noreply.gitfacet.com"
}
# small_commit <dir> <folder> <token> [bytes]: one new file of ~bytes in folder, message token.
small_commit() {
  local dir; dir="$(D "$1")"
  mkdir -p "$dir/$2"
  { echo "$3"; head -c "${4:-1024}" /dev/urandom | base64; } >"$dir/$2/$3.txt"
  git -C "$dir" add -A && git -C "$dir" commit -q -m "load: $3" >/dev/null
}
# Reads the whole log: with pipefail, `grep -q` would close the pipe early and fail the pipeline.
up_has_token() { up_git log --format=%s main | grep -- "$1" >/dev/null; }
# ready_probe <seconds> <interval> <file>: /ready latency samples "code seconds" in file.
ready_probe() {
  local end; end="$(perl -e "print time + $1")"
  : >"$3"
  while [ "$(perl -e 'print time')" -lt "$end" ]; do
    curl -s -o /dev/null -m 30 -w '%{http_code} %{time_total}\n' "$GW/ready" >>"$3" 2>/dev/null \
      || echo "000 30" >>"$3"
    sleep "$2"
  done
}

load_up() {
  for tool in docker git curl python3 perl; do
    command -v "$tool" >/dev/null || { echo "missing prerequisite: $tool" >&2; return 1; }
  done
  dataset_build || return 1
  echo "Starting upstream, relays and facet-engine ($PROJECT)…"
  compose up -d --build --quiet-pull upstream upstream-relay >"$WORK/compose-up.log" 2>&1 \
    || { cat "$WORK/compose-up.log" >&2; return 1; }
  local i
  for i in $(seq 1 50); do
    curl -fs -m 2 "$(relay_base upstream)/__relay/stats" >/dev/null 2>&1 && break
    sleep 0.2
  done
}
load_down() {
  [ -n "$MEM_PID" ] && kill "$MEM_PID" 2>/dev/null
  gw_stop
  if [ -z "${KEEP:-}" ]; then
    docker volume rm -f "$GW_CONT-tmp" >/dev/null 2>&1
    compose down -v -t 3 >/dev/null 2>&1
  fi
  return 0
}

# setup_test <aio|composed> [VAR=value…]: dataset reloaded, relays clean, fresh gateway, warm
# (repository admin ls-remote), counters reset.
setup_test() {
  REASONS=""
  rm -rf "$WORK/c/$SC"; mkdir -p "$WORK/c/$SC"
  dataset_load || { fail_reason setup "dataset loading failed"; return 1; }
  relay_clean upstream
  gw_start "$@" || { fail_reason setup "gateway did not become ready"; return 1; }
  gx admin ls-remote "$URL" >/dev/null 2>&1 || { fail_reason setup "warm-up read failed"; return 1; }
  relay_reset upstream
}
