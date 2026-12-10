#!/usr/bin/env bash
# Commit ID stability: essential for a stateless container.
. "$(dirname "$0")/../lib/common.sh"
scenario 09 "MUST HOLD + OBS" "The same view produces the same commit IDs, even after a clean josh-proxy restart"
env_ensure
setup_standard_upstream s09

FA=':[::company-brain/,::dev/]'
FB=":~(history=\"no-splice\")[:rev(<$C6:[::company-brain/],_:[::company-brain/,::rh/]):exclude[::rh/private/]]"
heads() { # HEAD of view A and view B, via fresh clones
  local a b
  rm -rf "$WORK/a" "$WORK/b"
  git clone -q "$(view_url s09 "$FA")" "$WORK/a" && a="$(git -C "$WORK/a" rev-parse HEAD)"
  git clone -q "$(view_url s09 "$FB")" "$WORK/b" && b="$(git -C "$WORK/b" rev-parse HEAD)"
  echo "${a:-error} ${b:-error}"
}
say "view A: $FA"
say "view B: $FB"
h1="$(heads)"; h2="$(heads)"
must "two consecutive requests: identical IDs" "$h1" "$h2"
josh_restart_clean
h3="$(heads)"
must "after clean josh-proxy restart (cache wiped): identical IDs" "$h1" "$h3"
# Pinned values: upstream is deterministic, so these IDs should only change if a josh
# upgrade alters filtering computation (worth watching across version bumps).
obs "view A HEAD commit ID" "0fc80e6fd4ec4e707a52a0295e2413bfacd16032" "${h3% *}"
obs "view B HEAD commit ID (time cutoff + exclusion)" \
  "cc45e2bc4984a8f68d17a7375434659888d976ee" "${h3#* }"
finish
