#!/usr/bin/env bash
# assert-main-head.sh <sha>
# Fails unless <sha> is still the head of the default branch (main) of $GITHUB_REPOSITORY. Used by
# cd-saas.yml before production is built or deployed: a re-run of an old run (possible for 30
# days) must never ship an older commit than the one now on main.
# Needs `gh` authenticated through GH_TOKEN (contents: read). Exit 0 when <sha> is the head, 1
# when it is not or when the head cannot be read, 64 on bad usage.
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
head=$(gh api "repos/$repo/git/ref/heads/$branch" --jq '.object.sha' 2>/dev/null) ||
  error "Head of $branch unknown" "cannot read the head of $branch in $repo: refusing to deploy production."
[[ $head =~ ^[0-9a-f]{40}$ ]] ||
  error "Head of $branch unknown" "unexpected answer for the head of $branch in $repo: refusing to deploy production."
if [[ $head != "$sha" ]]; then
  error "Not the head of $branch" "this run would deploy $sha, but $branch is now at $head. Production only ships the current head of $branch: this run (or re-run) is stopped before anything is built or published. The run triggered by $head deploys it."
fi
echo "assert-main-head: $sha is the head of $branch"
