#!/usr/bin/env bash
set -u -o pipefail

E2E_ROOT="${E2E_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
E2E_WORK="${E2E_WORK:-$E2E_ROOT/.work}"
PROXY_URL="${PROXY_URL:-}"
mkdir -p "$E2E_WORK"

# Proxy cases reuse the Git primitives and isolated config from the Rust E2E suite.
. "$E2E_ROOT/lib/e2e.sh"
COMPOSE=(docker compose -p "$PROJECT" --env-file "$PHASE0_DIR/versions.env" --env-file "$E2E_ROOT/versions.env"
  -f "$E2E_ROOT/compose.yaml" -f "$E2E_ROOT/compose.dev.yaml")

LAST_RC=0
LAST_STDOUT=
LAST_STDERR=
LAST_OUT=
CASE_CLIENT_SUMMARY=
CASE_UPSTREAM_SUMMARY=

run_git() {
  local user="$1"
  shift
  # mktemp: two parallel calls (case 05) never share temp files ($BASHPID does not exist
  # in macOS bash 3.2).
  local output_file error_file
  output_file="$(mktemp "$E2E_WORK/out.XXXXXX")"
  error_file="$(mktemp "$E2E_WORK/err.XXXXXX")"
  local git_options=(-c credential.helper=)
  if [ "$user" != anon ]; then
    local token
    token="$(printf '%s:%s' "$user" "$user" | base64 | tr -d '\r\n')"
    git_options+=("-c" "http.extraHeader=Authorization: Basic $token")
  fi
  GIT_TERMINAL_PROMPT=0 git "${git_options[@]}" "$@" >"$output_file" 2>"$error_file"
  LAST_RC=$?
  LAST_STDOUT="$(cat "$output_file")"
  LAST_STDERR="$(cat "$error_file")"
  LAST_OUT="$LAST_STDOUT$LAST_STDERR"
  rm -f "$output_file" "$error_file"
  return "$LAST_RC"
}

client_clone() {
  local user="$1" directory="$2"
  run_git "$user" clone "$PROXY_URL" "$directory"
}

client_fetch() {
  local user="$1" directory="$2" old_directory result
  old_directory="$PWD"
  cd "$directory" || return 1
  run_git "$user" fetch --prune origin
  result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_pull_rebase() {
  local user="$1" directory="$2" old_directory result
  old_directory="$PWD"
  cd "$directory" || return 1
  run_git "$user" pull --rebase origin main
  result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_push() {
  local user="$1" directory="$2" old_directory result
  shift 2
  old_directory="$PWD"
  cd "$directory" || return 1
  run_git "$user" push origin "$@"
  result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_commit_file() {
  local directory="$1" user="$2" relative_path="$3" content="$4" message="$5"
  mkdir -p "$(dirname "$directory/$relative_path")"
  printf '%s' "$content" >"$directory/$relative_path"
  git -C "$directory" add -- "$relative_path"
  git -C "$directory" -c user.name="$user" -c user.email="$user@users.noreply.gitfacet.com" commit -m "$message"
}

assert_client_ok() {
  [ "$LAST_RC" -eq 0 ] || { echo "client expected success (rc=$LAST_RC): $LAST_OUT" >&2; return 1; }
}
assert_client_fails() {
  [ "$LAST_RC" -ne 0 ] || { echo "client expected failure: $LAST_OUT" >&2; return 1; }
}
assert_client_output_contains() { [[ "$LAST_OUT" == *"$1"* ]]; }
assert_client_output_not_contains() { [[ "$LAST_OUT" != *"$1"* ]]; }
assert_client_file_exists() { [ -e "$1" ]; }
assert_client_file_absent() { [ ! -e "$1" ]; }
assert_client_file_contains() { grep -Fq -- "$2" "$1"; }

# Captured output, not pipes: `grep -q` exits on the first match, and with `pipefail` the writer killed
# by SIGPIPE turns that match into a miss, which would hide a leak. A history that git cannot read
# fails the assertion instead of passing as clean.
assert_client_history_not_contains() {
  local directory="$1" needle="$2" objects history
  objects="$(git -C "$directory" rev-list --all --objects)" || return 1
  history="$(git -C "$directory" log --all --stat --format='%B')" || return 1
  ! grep -Fq -- "$needle" <<<"$objects" || return 1
  ! grep -Fq -- "$needle" <<<"$history"
}

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" "$@"
}

upstream_exec() { compose exec -T upstream "$@"; }
upstream_head() { upstream_exec git -C /srv/private/depot.git rev-parse HEAD; }
upstream_commit_count() { upstream_exec git -C /srv/private/depot.git rev-list --count --all; }
upstream_branches() { upstream_exec git -C /srv/private/depot.git for-each-ref --format='%(refname:short)' refs/heads; }
upstream_merges() { upstream_exec git -C /srv/private/depot.git rev-list --merges main; }
upstream_tree_hash() { upstream_exec git -C /srv/private/depot.git rev-parse "main:$1"; }
upstream_file_content() { upstream_exec git -C /srv/private/depot.git show "main:$1"; }

assert_upstream_head_equals() { [ "$(upstream_head)" = "$1" ]; }
assert_upstream_head_changed() { [ "$(upstream_head)" != "$1" ]; }
assert_upstream_commit_count_equals() { [ "$(upstream_commit_count)" = "$1" ]; }
assert_upstream_only_main() { [ "$(upstream_branches | sed '/^$/d' | tr -d '\r')" = main ]; }
assert_upstream_linear_history() { [ -z "$(upstream_merges | sed '/^$/d')" ]; }
assert_upstream_file_contains() { upstream_file_content "$1" | grep -F -- "$2" >/dev/null; }
assert_upstream_tree_unchanged() { [ "$(upstream_tree_hash "$1")" = "$2" ]; }

report_verdict() {
  CASE_CLIENT_SUMMARY="$1"
  CASE_UPSTREAM_SUMMARY="$2"
  if [ -n "${CASE_RESULT_FILE:-}" ]; then
    printf '%s\t%s\n' "$CASE_CLIENT_SUMMARY" "$CASE_UPSTREAM_SUMMARY" >"$CASE_RESULT_FILE"
  fi
}
