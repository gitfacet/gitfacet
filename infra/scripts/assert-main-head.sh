#!/usr/bin/env bash
# assert-main-head.sh <sha>
# Fails unless <sha> is still the head of the default branch (main) of $GITHUB_REPOSITORY, dist
# release commits aside. Used by cd-saas.yml before production is built or deployed: a re-run of
# an old run (possible for 30 days) must never ship an older commit than the one now on main.
#
# After each successful ci run on main, cd-dist.yml pushes a bot commit
# "chore(dist): publish dist/release from <short sha> [skip ci]" that changes only dist/release/.
# So by the time production deploys, main is usually one such commit ahead of <sha>. Accepted:
#   - main is exactly <sha>;
#   - main is ahead of <sha> only by commits that are authored by github-actions[bot], have that
#     subject, have a single parent, and that together change only files under dist/release/.
# Everything else is refused: main behind or diverged, any other commit, a file outside
# dist/release/, a commit or file list the API may have truncated, an API error.
#
# Needs `gh` authenticated through GH_TOKEN (contents: read). Exit 0 when accepted, 1 when
# refused or when main cannot be compared, 64 on bad usage.
set -euo pipefail
if (($# != 1)) || ! [[ $1 =~ ^[0-9a-f]{40}$ ]]; then
  echo "usage: assert-main-head.sh <40-character commit sha>" >&2
  exit 64
fi
sha=$1
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
branch=${MAIN_BRANCH:-main}
bot='github-actions[bot]'
# The compare API returns at most 250 commits and 300 files without pagination: at or above these
# counts the lists may be incomplete, so the answer is not trusted.
max_commits=250 max_files=300
error() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=$1::$2"; else echo "assert-main-head: $2" >&2; fi
  exit 1
}
stop="Production only ships the latest commit of $branch (dist release commits aside): this run (or re-run) is stopped before anything is built or published."

# gh's error output is kept: it says why the API call failed.
cmp=$(gh api "repos/$repo/compare/$sha...$branch") ||
  error "Cannot compare with $branch" "cannot compare $sha with $branch in $repo (gh output above): refusing to deploy production."
jq -e 'type == "object" and (.status | type == "string")' >/dev/null 2>&1 <<<"$cmp" ||
  error "Cannot compare with $branch" "unexpected answer when comparing $sha with $branch in $repo: refusing to deploy production."

status=$(jq -r '.status' <<<"$cmp")
case $status in
  identical)
    echo "assert-main-head: $sha is the head of $branch"
    exit 0
    ;;
  ahead) ;;
  behind)
    error "Not on $branch" "$branch is behind $sha: this commit is no longer on $branch (history rewritten?). $stop"
    ;;
  diverged)
    error "Not on $branch" "$branch has diverged from $sha: this commit is no longer on $branch (history rewritten?). $stop"
    ;;
  *)
    error "Cannot compare with $branch" "unknown comparison status '$status' between $sha and $branch: refusing to deploy production."
    ;;
esac

# ahead: list what is on main after <sha>.
bad=$(jq -r --arg bot "$bot" --argjson maxc "$max_commits" --argjson maxf "$max_files" '
  def subject: (.commit.message // "") | split("\n")[0];
  if (.behind_by != 0) then "behind_by is \(.behind_by), not 0"
  elif ((.commits | type) != "array" or (.files | type) != "array") then "commit or file list missing"
  elif (.ahead_by != (.commits | length)) then "ahead_by (\(.ahead_by)) differs from the \(.commits | length) commits listed"
  elif ((.commits | length) >= $maxc) then "\(.commits | length) commits: the list may be truncated"
  elif ((.files | length) >= $maxf) then "\(.files | length) files: the list may be truncated"
  else
    ([.commits[]
      | select((.author.login // "") != $bot
          or (.commit.author.name // "") != $bot
          or ((.parents // []) | length) != 1
          or (subject | test("^chore\\(dist\\): publish dist/release from [0-9a-f]{7,40} \\[skip ci\\]$") | not))
      | "commit \(.sha // "?"): \(subject) (author \(.author.login // .commit.author.name // "?"))"]
     + [.files[]
      | select(((.filename // "") | startswith("dist/release/") | not)
          or ((.previous_filename // "dist/release/") | startswith("dist/release/") | not))
      | "file \(.filename // "?") (\(.status // "?"))"])
    | .[]
  end' <<<"$cmp" 2>&1) ||
  error "Cannot compare with $branch" "cannot read the comparison of $sha with $branch: refusing to deploy production."

head=$(jq -r '.commits[-1].sha // "?"' <<<"$cmp")
if [[ -n $bad ]]; then
  if [[ -z ${GITHUB_ACTIONS:-} ]]; then printf '%s\n' "$bad" >&2; else printf '%s\n' "$bad"; fi
  error "Not the head of $branch" "this run would deploy $sha, but $branch is now at $head with changes other than dist release commits (listed above). $stop A newer commit on $branch is deployed by its own cd-saas run, if its ci run succeeds."
fi
echo "assert-main-head: $sha is the head of $branch apart from $(jq -r '.ahead_by' <<<"$cmp") dist release commit(s) (now at $head)"
