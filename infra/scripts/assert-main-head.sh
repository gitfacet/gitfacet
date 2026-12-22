#!/usr/bin/env bash
# assert-main-head.sh <sha>
# Refuses to deploy unless the requested commit is exactly the current main head.
set -euo pipefail
if (($# != 1)) || ! [[ $1 =~ ^[0-9a-f]{40}$ ]]; then
  echo "usage: assert-main-head.sh <40-character commit sha>" >&2
  exit 64
fi
sha=$1
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
branch=${MAIN_BRANCH:-main}
error() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=$1::$2"; else echo "assert-main-head: $2" >&2; fi
  exit 1
}
cmp=$(gh api "repos/$repo/compare/$sha...$branch") || error "Cannot compare with $branch" "cannot compare $sha with $branch in $repo: refusing to deploy production."
jq -e 'type == "object" and (.status | type == "string")' >/dev/null 2>&1 <<<"$cmp" || error "Cannot compare with $branch" "unexpected comparison response: refusing to deploy production."
status=$(jq -r '.status' <<<"$cmp")
if [ "$status" = identical ]; then
  echo "assert-main-head: $sha is the head of $branch"
  exit 0
fi
error "Not the head of $branch" "requested $sha is not exactly the current $branch head (comparison status=$status): refusing to deploy production."
