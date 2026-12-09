#!/usr/bin/env bash
set -u -o pipefail

E2E_ROOT="${E2E_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
E2E_WORK="${E2E_WORK:-$E2E_ROOT/.work}"
PROXY_URL="${PROXY_URL:-}"
mkdir -p "$E2E_WORK"

LAST_RC=0
LAST_STDOUT=
LAST_STDERR=
LAST_OUT=
CASE_CLIENT_SUMMARY=""
CASE_UPSTREAM_SUMMARY=""

run_git() {
  local user=$1
  shift
  local output_file="$E2E_WORK/out-$$-${BASHPID:-0}"
  local error_file="$E2E_WORK/err-$$-${BASHPID:-0}"
  local -a git_options=(-c credential.helper=)

  if [[ "$user" != anon ]]; then
    local token
    # Envoie <user>:<user> pour compatibilité avec les proxies lisant le username
    # (server/crates/gateway) comme ceux lisant le mot de passe (IDENTITY_PROVIDER=dev).
    token=$(printf '%s:%s' "$user" "$user" | base64 | tr -d '\r\n')
    git_options+=("-c" "http.extraHeader=Authorization: Basic $token")
  fi

  GIT_TERMINAL_PROMPT=0 git "${git_options[@]}" "$@" >"$output_file" 2>"$error_file"
  LAST_RC=$?
  LAST_STDOUT=$(cat "$output_file")
  LAST_STDERR=$(cat "$error_file")
  LAST_OUT="$LAST_STDOUT$LAST_STDERR"
  rm -f "$output_file" "$error_file"
  return "$LAST_RC"
}

client_clone() {
  local user=$1
  local directory=$2
  run_git "$user" clone "$PROXY_URL" "$directory"
}

client_fetch() {
  local user=$1
  local directory=$2
  local old_directory
  old_directory=$PWD
  cd "$directory" || return 1
  run_git "$user" fetch --prune origin
  local result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_pull_rebase() {
  local user=$1
  local directory=$2
  local old_directory
  old_directory=$PWD
  cd "$directory" || return 1
  run_git "$user" pull --rebase origin main
  local result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_push() {
  local user=$1
  local directory=$2
  shift 2
  local old_directory
  old_directory=$PWD
  cd "$directory" || return 1
  run_git "$user" push origin "$@"
  local result=$?
  cd "$old_directory" || return 1
  return "$result"
}

client_commit_file() {
  local directory=$1
  local user=$2
  local relative_path=$3
  local content=$4
  local message=$5
  mkdir -p "$(dirname "$directory/$relative_path")"
  printf '%s' "$content" >"$directory/$relative_path"
  git -C "$directory" add -- "$relative_path"
  git -C "$directory" -c user.name="$user" -c user.email="$user@example.test" commit -m "$message"
}

assert_client_ok() {
  if [[ "$LAST_RC" -ne 0 ]]; then
    echo "client expected success (rc=$LAST_RC): $LAST_OUT" >&2
    return 1
  fi
}

assert_client_fails() {
  if [[ "$LAST_RC" -eq 0 ]]; then
    echo "client expected failure: $LAST_OUT" >&2
    return 1
  fi
}

assert_client_output_contains() {
  if [[ "$LAST_OUT" != *"$1"* ]]; then
    echo "client output does not contain '$1': $LAST_OUT" >&2
    return 1
  fi
}

assert_client_output_not_contains() {
  if [[ "$LAST_OUT" == *"$1"* ]]; then
    echo "client output unexpectedly contains '$1': $LAST_OUT" >&2
    return 1
  fi
}

assert_client_file_exists() {
  if [[ ! -e "$1" ]]; then
    echo "expected client file: $1" >&2
    return 1
  fi
}

assert_client_file_absent() {
  if [[ -e "$1" ]]; then
    echo "unexpected client file: $1" >&2
    return 1
  fi
}

assert_client_file_contains() {
  if ! grep -Fq -- "$2" "$1"; then
    echo "client file '$1' does not contain '$2'" >&2
    return 1
  fi
}

assert_client_history_not_contains() {
  local directory=$1
  local needle=$2
  if git -C "$directory" rev-list --all --objects | grep -Fq -- "$needle"; then
    echo "client history unexpectedly contains '$needle' in object paths" >&2
    return 1
  fi
  if git -C "$directory" log --all --stat --format='%B' | grep -Fq -- "$needle"; then
    echo "client history unexpectedly contains '$needle' in commits" >&2
    return 1
  fi
}

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose \
    --env-file "$E2E_ROOT/versions.env" \
    -f "$E2E_ROOT/compose.yaml" -p gitfacet-demo-harness "$@"
}

upstream_exec() {
  compose exec -T upstream "$@"
}

upstream_head() {
  upstream_exec git -C /srv/private/demo.git rev-parse HEAD
}

upstream_commit_count() {
  upstream_exec git -C /srv/private/demo.git rev-list --count --all
}

upstream_branches() {
  upstream_exec git -C /srv/private/demo.git for-each-ref --format='%(refname:short)' refs/heads
}

upstream_merges() {
  upstream_exec git -C /srv/private/demo.git rev-list --merges main
}

upstream_tree_hash() {
  upstream_exec git -C /srv/private/demo.git rev-parse "main:$1"
}

upstream_file_content() {
  upstream_exec git -C /srv/private/demo.git show "main:$1"
}

assert_upstream_head_equals() {
  local actual
  actual=$(upstream_head)
  if [[ "$actual" != "$1" ]]; then
    echo "upstream HEAD '$actual' != '$1'" >&2
    return 1
  fi
}

assert_upstream_head_changed() {
  local actual
  actual=$(upstream_head)
  if [[ "$actual" == "$1" ]]; then
    echo "upstream HEAD did not change from '$1'" >&2
    return 1
  fi
}

assert_upstream_commit_count_equals() {
  local actual
  actual=$(upstream_commit_count)
  if [[ "$actual" != "$1" ]]; then
    echo "upstream commit count '$actual' != '$1'" >&2
    return 1
  fi
}

assert_upstream_only_main() {
  local branches
  branches=$(upstream_branches | sed '/^$/d' | tr -d '\r')
  if [[ "$branches" != main ]]; then
    echo "upstream branches are not exactly main: $branches" >&2
    return 1
  fi
}

assert_upstream_linear_history() {
  local merges
  merges=$(upstream_merges | sed '/^$/d' | tr -d '\r')
  if [[ -n "$merges" ]]; then
    echo "upstream contains merge commits: $merges" >&2
    return 1
  fi
}

assert_upstream_file_contains() {
  if ! upstream_file_content "$1" | grep -Fq -- "$2"; then
    echo "upstream file '$1' does not contain '$2'" >&2
    return 1
  fi
}

assert_upstream_tree_unchanged() {
  local actual
  actual=$(upstream_tree_hash "$1")
  if [[ "$actual" != "$2" ]]; then
    echo "upstream tree '$1' changed from '$2' to '$actual'" >&2
    return 1
  fi
}

report_verdict() {
  CASE_CLIENT_SUMMARY=$1
  CASE_UPSTREAM_SUMMARY=$2
  if [[ -n "${CASE_RESULT_FILE:-}" ]]; then
    printf '%s\t%s\n' "$CASE_CLIENT_SUMMARY" "$CASE_UPSTREAM_SUMMARY" >"$CASE_RESULT_FILE"
  fi
}
