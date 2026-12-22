#!/usr/bin/env bash
# assert-main-head.sh <sha>
# Fails unless <sha> is still the exact head of the default branch (main) of $GITHUB_REPOSITORY.
# Used by cd-saas.yml before production is built or deployed. A re-run of an old workflow must
# never ship an older commit than the one now on main.
#
# Needs `gh` authenticated through GH_TOKEN (contents: read). Exit 0 when accepted, 1 when
# refused or when main cannot be compared, and 64 on bad usage.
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
