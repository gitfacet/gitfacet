#!/usr/bin/env bash
# Shared helpers for tests/e2e/run-cd-live-github.sh (loaded via `source`).
#
# Variables expected from caller: CD_E2E_GITHUB_TOKEN, CD_E2E_REPO, WORK, GW (gateway URL),
# GFCT_BIN.
# shellcheck shell=bash

# --- Logs --------------------------------------------------------------------------------

# Line-by-line filter: replaces the GitHub token, its base64 form, any recognizable GitHub
# token, and any JWT with ***. Values are read from the environment, never passed as
# arguments (so they never appear on any command line).
redact() {
  python3 -u -c '
import os, re, sys
secrets = [s for s in (os.environ.get("CD_E2E_GITHUB_TOKEN", ""), os.environ.get("CD_E2E_TOKEN_B64", "")) if s]
patterns = re.compile(
    r"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*"
    r"|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}"
)
for line in sys.stdin:
    for s in secrets:
        line = line.replace(s, "***")
    sys.stdout.write(patterns.sub("***", line))
'
}

log() { printf '[cd-live] %s\n' "$*"; }
die() { printf '[cd-live] ERROR: %s\n' "$*" >&2; exit 1; }

# --- Direct Git to GitHub (test repository admin token) ----------------------------------

# Token passed via environment (GIT_CONFIG_*), never in a URL or CLI argument.
gh_git() {
  GIT_TERMINAL_PROMPT=0 \
    GIT_CONFIG_COUNT=2 \
    GIT_CONFIG_KEY_0=http.https://github.com/.extraheader \
    GIT_CONFIG_VALUE_0="AUTHORIZATION: basic ${CD_E2E_TOKEN_B64}" \
    GIT_CONFIG_KEY_1=credential.helper \
    GIT_CONFIG_VALUE_1='' \
    git "$@"
}

# CD_E2E_REMOTE_URL: alternate repository (local test of reset against a bare repo).
gh_url() { printf '%s' "${CD_E2E_REMOTE_URL:-https://github.com/$CD_E2E_REPO.git}"; }

# Commit ID of `refs/heads/<branch>` on GitHub (empty if absent).
gh_head() {
  gh_git ls-remote "$(gh_url)" "refs/heads/$1" | awk '{print $1}'
}

# --- Git via gateway, as the given identity ----------------------------------------------

# All output seen by the client is appended (redacted) to client-output.log, scanned by L6.
# Last output available in GW_OUT; git exit code preserved.
GW_OUT=""
gw_git() {
  local id="$1" rc=0
  shift
  GW_OUT="$(GF_CONFIG_DIR="$WORK/gf-$id" GIT_TERMINAL_PROMPT=0 \
    git -c credential.helper= \
    -c "credential.helper=!'$GFCT_BIN' auth git-credential" \
    -c user.name="$id CD" -c user.email="$id@externe.example" \
    "$@" 2>&1)" || rc=$?
  printf '### [%s] git %s (code %s)\n%s\n' "$id" "$*" "$rc" "$GW_OUT" | redact >>"$WORK/client-output.log"
  return "$rc"
}

gw_url() { printf '%s/%s.git' "$GW" "$CD_E2E_REPO"; }

# --- Assertions --------------------------------------------------------------------------

# fail <message>: prints the reason and returns 1 (use as `fail ...; return 1`).
fail() { printf '      ✗ %s\n' "$*"; return 1; }

# The clone <dir> contains neither hidden paths nor hidden objects anywhere in its history
# (IDs in HIDDEN_OIDS).
assert_hidden_absent() {
  local d="$1" oid names objects
  if [ -e "$d/direction" ] || [ -e "$d/rh" ]; then
    fail "$d: direction/ or rh/ present in working tree"
    return 1
  fi
  # Captured output, not a pipe: with pipefail, `grep -q` exiting on the first match kills git by
  # SIGPIPE and the leak would be reported as absent.
  names="$(GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0 git -C "$d" log --all --name-only --format=)" || { fail "$d: git log --all failed"; return 1; }
  if grep -Eq '^(direction|rh)/' <<<"$names"; then
    fail "$d: direction/ or rh/ in git log --all"
    return 1
  fi
  objects="$(GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0 git -C "$d" rev-list --objects --all)" || { fail "$d: git rev-list --objects failed"; return 1; }
  for oid in $HIDDEN_OIDS; do
    if grep -q "^$oid" <<<"$objects"; then
      fail "$d: hidden object $oid in rev-list --objects"
      return 1
    fi
    if GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0 git -C "$d" cat-file -e "$oid" 2>/dev/null; then
      fail "$d: hidden object $oid present (cat-file -e)"
      return 1
    fi
  done
  return 0
}

# HEAD of main on GitHub equals <expected>.
assert_github_main() {
  local got
  got="$(gh_head main)"
  if [ "$got" != "$1" ]; then
    fail "GitHub main = ${got:-<absent>}, expected $1"
    return 1
  fi
}

# The last push through the gateway was cleanly denied.
assert_refused() {
  local rc="$1"
  if [ "$rc" -eq 0 ]; then
    fail "push wrongly accepted"
    return 1
  fi
  if ! grep -Eq 'git-acl: (denied|refusé)' <<<"$GW_OUT"; then
    fail "refusal without 'git-acl: denied': $(tail -n 3 <<<"$GW_OUT" | tr '\n' ' ')"
    return 1
  fi
}
