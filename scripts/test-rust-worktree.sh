#!/usr/bin/env bash
# Fast local checks for the permissions library and Core, separate from CI.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
common=$(git rev-parse --path-format=absolute --git-common-dir)
cache="$common/gitfacet-rust-tests"
# Turbo rejects --force with --cache. Write-only mode refreshes local results.
mode=local:rw
if [[ ${1:-} == --force ]]; then mode=local:w; shift; fi
if (( $# )); then echo 'Usage: npm run test:rust [-- --force]' >&2; exit 2; fi
GITFACET_TEST_RUSTC=$("${RUSTC:-${CARGO_BUILD_RUSTC:-rustc}}" -vV)
export GITFACET_TEST_RUSTC
if [[ -d "$cache" ]]; then
  # A concurrent worktree may have removed the same expired entry.
  find "$cache" -maxdepth 1 -type f -mtime +14 \
    \( -name '*.tar.zst' -o -name '*-meta.json' -o -name '*-manifest.json' \) -exec rm -f -- {} +
fi
exec ./node_modules/.bin/turbo run acl-unit acl-integration gitacl-core \
  --root-turbo-json=tests/ci/turbo-rust.json --concurrency=1 \
  --cache-dir="$cache" --cache="$mode" --output-logs=new-only --continue
