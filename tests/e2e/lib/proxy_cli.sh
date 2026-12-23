#!/usr/bin/env bash
set -u -o pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
REPO_ROOT=$(cd "$ROOT/../.." && pwd)
if [[ -d "$HOME/.cargo/bin" ]]; then
  PATH="$HOME/.cargo/bin:$PATH"
  export PATH
fi
source "$ROOT/lib/proxy_harness.sh"

PIDFILE="$E2E_WORK/proxy.pid"
LOGFILE="$E2E_WORK/proxy.log"

fail() {
  echo "E2E: $*" >&2
  return 1
}

die() {
  fail "$*"
  exit 1
}

upstream_port() {
  compose port upstream 80 | sed -nE 's/.*:([0-9]+)$/\1/p'
}

facet_engine_port() { upstream_port; }

reset_repo() {
  setup_demo || die "upstream reset failed"
}

up() {
  ensure_demo_bundle || die "unable to prepare demo bundle"
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain compose up -d --build upstream || die "Docker startup failed"
  reset_repo
  local port jport
  port=$(upstream_port)
  jport=$(upstream_port)
  [[ -n "$port" ]] || die "upstream port not found"
  [[ -n "$jport" ]] || die "facet-engine port not found"
  echo "UPSTREAM_PROVIDER=http-token"
  echo "UPSTREAM_REPO_URL=http://127.0.0.1:$port/private/depot.git"
  echo "UPSTREAM_TOKEN=jeton-de-service-amont"
  echo "FACET_ENGINE_URL=http://127.0.0.1:$jport"
  echo "IDENTITY_PROVIDER=dev"
  echo "REPO_NAME=depot"
  echo "GITACL_CACHE_DIR=/tmp/git-acl"
  echo "GITACL_STATE_DIR=/tmp/git-acl"
  echo "GITACL_UPSTREAM_URL=http://127.0.0.1:$port"
  echo "GITACL_REPO=private/depot"
  echo "UPSTREAM_BACKEND=local-git"
  echo "GITACL_UPSTREAM_USER=svc"
  echo "GITACL_UPSTREAM_TOKEN=jeton-de-service-amont"
}

inspect_repo() {
  echo "HEAD: $(upstream_head)"
  echo "Branches:"
  upstream_branches
  echo "History:"
  upstream_exec git -C /srv/private/depot.git log --oneline -n 10
  echo "Tree of main:"
  upstream_exec git -C /srv/private/depot.git ls-tree -r --name-only main
}

stop_proxy() {
  if [[ -s "$PIDFILE" ]]; then
    kill "$(cat "$PIDFILE")" 2>/dev/null || true
    wait "$(cat "$PIDFILE")" 2>/dev/null || true
  fi
  rm -f "$PIDFILE"
}

free_port() {
  python3 - <<'PY'
import socket
sock = socket.socket()
sock.bind(("127.0.0.1", 0))
print(sock.getsockname()[1])
sock.close()
PY
}

wait_proxy_ready() {
  local base=$1
  local deadline=$((SECONDS + 15))
  while (( SECONDS < deadline )); do
    if curl --silent --show-error --fail --max-time 1 "$base/ready" >/dev/null 2>&1 \
      || curl --silent --show-error --fail --max-time 1 "$base/healthz" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done
  echo "Proxy not ready after 15s. Logs:" >&2
  cat "$LOGFILE" >&2 2>/dev/null || true
  return 1
}

start_proxy_command() {
  local command=$1
  local port=$2
  local upstream_url="http://127.0.0.1:$(upstream_port)/private/depot.git"
  local facet_engine_url="http://127.0.0.1:$(upstream_port)"
  mkdir -p "$E2E_WORK"
  : >"$LOGFILE"
  PORT="$port" \
  IDENTITY_PROVIDER=dev \
  UPSTREAM_PROVIDER=http-token \
  UPSTREAM_REPO_URL="$upstream_url" \
  UPSTREAM_TOKEN=jeton-de-service-amont \
  FACET_ENGINE_URL="$facet_engine_url" \
  REPO_NAME=depot \
  sh -c "$command" >"$LOGFILE" 2>&1 &
  echo $! >"$PIDFILE"
  if ! wait_proxy_ready "http://127.0.0.1:$port"; then
    stop_proxy
    return 1
  fi
}

start_rust_gateway() {
  local port=$1 facet_engine_port_num upstream_port_num
  facet_engine_port_num=$(upstream_port) || die "upstream port not found"
  upstream_port_num=$(upstream_port) || die "upstream port not found"
  local facet_engine_url="http://127.0.0.1:${facet_engine_port_num}"
  local upstream_url="http://127.0.0.1:${upstream_port_num}"
  local state_dir="$E2E_WORK/gateway-state"
  command -v cargo >/dev/null 2>&1 || die "cargo not found (install Rust or add ~/.cargo/bin to PATH)"
  (cd "$REPO_ROOT/server" && cargo build -q -p git-acl-gateway) || die "building server/ (git-acl-gateway) failed"
  rm -rf "$state_dir"
  mkdir -p "$E2E_WORK" "$state_dir"
  : >"$LOGFILE"
  IDENTITY_PROVIDER=dev \
  UPSTREAM_BACKEND=local-git \
  GITACL_LISTEN="127.0.0.1:$port" \
  GITACL_CACHE_DIR=/tmp/git-acl \
  GITACL_STATE_DIR=/tmp/git-acl \
  GITACL_UPSTREAM_URL="$upstream_url" \
  GITACL_REPO="private/depot" \
  GITACL_BRANCH="main" \
  GITACL_STATE_DIR="$state_dir" \
  GITACL_UPSTREAM_USER="svc" \
  GITACL_UPSTREAM_TOKEN="jeton-de-service-amont" \
  RUST_LOG="${RUST_LOG:-warn}" \
  "$REPO_ROOT/server/target/debug/git-acl-gateway" >"$LOGFILE" 2>&1 &
  echo $! >"$PIDFILE"
  if ! wait_proxy_ready "http://127.0.0.1:$port"; then
    stop_proxy
    return 1
  fi
}

run_case_list() {
  local requested=$1
  if [[ -z "$requested" ]]; then
    find "$ROOT/proxy-cases" -maxdepth 1 -type f -name '[0-9][0-9]-*.sh' -print \
      | sort \
      | sed -E 's#^.*/([0-9][0-9])-.*\.sh$#\1#'
    return
  fi
  tr ' ' '\n' <<<"$requested" | sed -E 's/^([0-9])$/0\1/'
}

test_suite() {
  local proxy_url=${PROXY_URL:-}
  local proxy_command=${PROXY_CMD:-}
  local use_gateway=0
  local requested=
  local -a arguments=()
  shift
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --gateway)
        use_gateway=1
        shift
        ;;
      --proxy-url)
        [[ $# -ge 2 ]] || die "--proxy-url expects a URL"
        proxy_url=$2
        shift 2
        ;;
      --proxy-cmd)
        [[ $# -ge 2 ]] || die "--proxy-cmd expects a command"
        proxy_command=$2
        shift 2
        ;;
      --help|-h)
        echo "usage: $0 proxy-test [--gateway | --proxy-url URL | --proxy-cmd CMD] [01 02 ...]"
        return 0
        ;;
      *)
        arguments+=("$1")
        shift
        ;;
    esac
  done
  requested="${arguments[*]-}"

  up >/dev/null
  trap 'stop_proxy' EXIT
  local proxy_started=0
  if (( use_gateway )) || { [[ -z "$proxy_command" && -z "$proxy_url" ]]; }; then
    local port
    port=$(free_port)
    start_rust_gateway "$port" || die "starting git-acl-gateway failed"
    proxy_url="http://127.0.0.1:$port/private/depot.git"
    proxy_started=1
  elif [[ -n "$proxy_command" ]]; then
    local port
    port=$(free_port)
    start_proxy_command "$proxy_command" "$port" || die "starting proxy failed"
    proxy_url="http://127.0.0.1:$port/depot.git"
    proxy_started=1
  fi
  PROXY_URL=$proxy_url
  export PROXY_URL

  local overall=0
  local case_id case_file result_file status started ended duration client_summary upstream_summary
  local -a case_ids=()
  while IFS= read -r case_id; do
    [[ -n "$case_id" ]] && case_ids+=("$case_id")
  done < <(run_case_list "$requested")

  printf '%-5s | %-7s | %-6s | %-34s | %s\n' "CASE" "STATUS" "TIME" "CLIENT RESPONSE" "FINAL UPSTREAM REPO STATE"
  printf '%s\n' "----- | ------- | ------ | ---------------------------------- | ------------------------------------"
  for case_id in "${case_ids[@]}"; do
    case_file=$(find "$ROOT/proxy-cases" -maxdepth 1 -type f -name "$case_id-*.sh" -print -quit)
    [[ -n "$case_file" ]] || { echo "case not found: $case_id" >&2; overall=1; continue; }
    reset_repo >/dev/null || { overall=1; continue; }
    BASE_SHA=$(upstream_head)
    export BASE_SHA
    result_file="$E2E_WORK/result-$case_id"
    rm -f "$result_file"
    export CASE_RESULT_FILE="$result_file"
    started=$SECONDS
    if bash "$case_file" </dev/null; then
      status=PASS
    else
      status=FAIL
      overall=1
    fi
    ended=$SECONDS
    duration=$((ended - started))s
    if [[ -s "$result_file" ]]; then
      IFS=$'\t' read -r client_summary upstream_summary <"$result_file"
    else
      client_summary="not verified"
      upstream_summary="not verified"
    fi
    printf '%-5s | %-7s | %-6s | %-34s | %s\n' \
      "$case_id" "$status" "$duration" "$client_summary" "$upstream_summary"
  done
  unset CASE_RESULT_FILE BASE_SHA
  if (( proxy_started )); then
    stop_proxy
  fi
  return "$overall"
}

self_test() {
  trap 'stop_proxy; compose down -v >/dev/null 2>&1 || true; rm -rf "$E2E_WORK"' EXIT
  up
  inspect_repo
  local initial_sha
  initial_sha=$(upstream_exec git -C /srv/private/depot.git rev-parse 'a98ef33^{commit}')
  [[ "$(upstream_head)" == "$initial_sha" ]] || die "unexpected initial SHA"
  local fixture_directory
  for fixture_directory in company-brain dev direction rh users; do
    upstream_exec git -C /srv/private/depot.git ls-tree -d --name-only main \
      | grep -Fx "$fixture_directory" >/dev/null || die "missing fixture: $fixture_directory"
  done

  local port
  port=$(free_port)
  start_proxy_command "python3 '$ROOT/lib/passthrough_stub.py'" "$port" || die "starting stub failed"
  PROXY_URL="http://127.0.0.1:$port/depot.git"
  export PROXY_URL
  rm -rf "$E2E_WORK/self-alice" "$E2E_WORK/self-bob"
  client_clone alice "$E2E_WORK/self-alice" || die "clone alice"
  assert_client_ok || die "clone alice"
  client_clone bob "$E2E_WORK/self-bob" || die "clone bob"
  assert_client_ok || die "clone bob"
  run_git anon ls-remote "$PROXY_URL"
  assert_client_fails || die "anon accepted"
  [[ "$(curl --silent --output /dev/null --write-out '%{http_code}' "$PROXY_URL/info/refs?service=git-upload-pack")" == 401 ]] \
    || die "anon not rejected with HTTP 401"
  run_git ../bad ls-remote "$PROXY_URL"
  assert_client_fails || die "invalid login accepted"
  local invalid_auth
  invalid_auth=$(printf 'x-access-token:../bad' | base64 | tr -d '\r\n')
  [[ "$(curl --silent --output /dev/null --write-out '%{http_code}' -H "Authorization: Basic $invalid_auth" "$PROXY_URL/info/refs?service=git-upload-pack")" == 401 ]] \
    || die "invalid login not rejected with HTTP 401"

  local before
  before=$(upstream_head)
  git -C "$E2E_WORK/self-alice" config user.email alice@users.noreply.gitfacet.com
  git -C "$E2E_WORK/self-alice" config user.name alice
  printf 'self-test\n' >>"$E2E_WORK/self-alice/users/alice/notes.md"
  git -C "$E2E_WORK/self-alice" add users/alice/notes.md
  git -C "$E2E_WORK/self-alice" commit -qm self-test
  client_push alice "$E2E_WORK/self-alice" HEAD:main
  assert_client_ok || die "push alice: $LAST_OUT"
  assert_upstream_head_changed "$before" || die "HEAD unchanged after push alice"
  assert_upstream_file_contains users/alice/notes.md self-test || die "alice file missing"

  reset_repo
  rm -rf "$E2E_WORK/con-alice" "$E2E_WORK/con-bob"
  client_clone alice "$E2E_WORK/con-alice" || die "clone concurrency alice"
  client_clone bob "$E2E_WORK/con-bob" || die "clone concurrency bob"
  client_commit_file "$E2E_WORK/con-alice" alice users/alice/notes.md "parallel alice\n" parallel-alice || die "commit alice"
  client_commit_file "$E2E_WORK/con-bob" bob users/bob/notes.md "parallel bob\n" parallel-bob || die "commit bob"
  local alice_rc_file="$E2E_WORK/con-alice.rc" bob_rc_file="$E2E_WORK/con-bob.rc"
  (client_push alice "$E2E_WORK/con-alice" HEAD:main; echo $? >"$alice_rc_file") &
  local alice_pid=$!
  (client_push bob "$E2E_WORK/con-bob" HEAD:main; echo $? >"$bob_rc_file") &
  local bob_pid=$!
  wait "$alice_pid" "$bob_pid"
  local alice_rc bob_rc
  alice_rc=$(cat "$alice_rc_file")
  bob_rc=$(cat "$bob_rc_file")
  if [[ "$alice_rc" -ne 0 ]]; then
    client_pull_rebase alice "$E2E_WORK/con-alice" || die "rebase alice: $LAST_OUT"
    client_push alice "$E2E_WORK/con-alice" HEAD:main || die "second push alice: $LAST_OUT"
  fi
  if [[ "$bob_rc" -ne 0 ]]; then
    client_pull_rebase bob "$E2E_WORK/con-bob" || die "rebase bob: $LAST_OUT"
    client_push bob "$E2E_WORK/con-bob" HEAD:main || die "second push bob: $LAST_OUT"
  fi
  assert_upstream_only_main || die "unexpected branch after concurrency"
  assert_upstream_linear_history || die "non-linear history after concurrency"
  assert_upstream_file_contains users/alice/notes.md 'parallel alice' || die "concurrent alice file missing"
  assert_upstream_file_contains users/bob/notes.md 'parallel bob' || die "concurrent bob file missing"

  reset_repo
  assert_upstream_head_equals "$initial_sha" || die "reset did not restore initial SHA"
  echo "SELF-TEST PASS"
}

down() {
  local purge_cache=0
  [[ "${2:-}" == --purge-cache ]] && purge_cache=1
  stop_proxy
  compose down -v >/dev/null 2>&1 || true
  rm -rf "$E2E_WORK"
  if (( purge_cache )); then
    rm -rf "$ROOT/.cache"
  fi
}

case "${1:-}" in
  up) up ;;
  reset) reset_repo ;;
  inspect) inspect_repo ;;
  proxy-test) test_suite "$@" ;;
  self-test) self_test ;;
  down) down "$@" ;;
  *)
    echo "usage: $0 {up|reset|inspect|proxy-test|self-test|down [--purge-cache]}" >&2
    exit 2
    ;;
esac
