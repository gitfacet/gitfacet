#!/usr/bin/env bash
# Builds the initial tree of the `gitfacet/git-acl-cd-e2e` test repository in <dir> and a
# single deterministic commit (fixed author, timestamps, message, and contents). Prints its
# SHA and fails if it differs from tests/e2e/live/SEED_SHA.
#
# Usage: tests/e2e/live/seed.sh <dir>
#   SEED_SHA_PRINT_ONLY=1: print the SHA without comparing (for updating SEED_SHA).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
dir="${1:?usage: seed.sh <dir>}"

if [ -e "$dir" ] && [ -n "$(ls -A "$dir" 2>/dev/null)" ]; then
  echo "seed.sh: $dir exists and is not empty" >&2
  exit 2
fi
mkdir -p "$dir"

# Isolate git from any host configuration: the output depends solely on this script.
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME="GitFacet CD"
export GIT_AUTHOR_EMAIL="cd@gitfacet.test"
export GIT_COMMITTER_NAME="GitFacet CD"
export GIT_COMMITTER_EMAIL="cd@gitfacet.test"
export GIT_AUTHOR_DATE="2026-01-01T09:00:00Z"
export GIT_COMMITTER_DATE="2026-01-01T09:00:00Z"
export TZ=UTC

put() { mkdir -p "$(dirname "$dir/$1")"; printf '%b' "$2" >"$dir/$1"; }

# Note: fixture contents and commit message below are intentionally immutable so the
# resulting commit SHA stays pinned to tests/e2e/live/SEED_SHA (update both together).
# etienne is the repository admin (admin in the root .permissions, ADR-019) and the local admin
# of the two closed folders, so he still sees them.
put .org/users.yaml              'version: 2\nusers:\n  alice:\n    email: alice@externe.example\n  bob:\n    email: bob@externe.example\n  etienne:\n    email: etienne@externe.example\n'
put .org/groups/dev.yaml         'version: 1\nmembers:\n  - alice\n'
put .permissions                 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n'
put README.md                    '# git-acl-cd-e2e\n\nDépôt de test du banc cd-e2e-live de GitFacet.\nIl est remis à zéro à chaque exécution : ne rien y garder.\n'
put dev/.permissions             'version: 2\ninherit: true\ngrants:\n  "@dev": write\n'
put dev/notes.md                 'Notes de l équipe dev\n'
put dev/a-supprimer.md           'Fichier supprimé par le scénario L3\n'
put direction/.permissions       'version: 2\ninherit: false\ngrants:\n  etienne: admin\n'
put direction/strategie.md       'Stratégie confidentielle\nMARQUEUR_DIRECTION_7f3a\n'
put rh/confidentiel/.permissions 'version: 2\ninherit: false\ngrants:\n  etienne: admin\n'
put rh/confidentiel/salaires.md  'Grille confidentielle\nMARQUEUR_SALAIRES_42\n'

git -C "$dir" init -q --object-format=sha1 -b main
git -C "$dir" -c core.autocrlf=false -c core.fileMode=false add -A
git -C "$dir" -c commit.gpgsign=false -c core.autocrlf=false \
  commit -q --no-verify -m "seed: état initial cd-e2e-live"
sha="$(git -C "$dir" rev-parse HEAD)"
echo "$sha"

if [ -n "${SEED_SHA_PRINT_ONLY:-}" ]; then
  exit 0
fi
expected="$(tr -d '[:space:]' <"$HERE/SEED_SHA" 2>/dev/null || true)"
if [ "$sha" != "$expected" ]; then
  echo "seed.sh: got commit $sha, expected ${expected:-<SEED_SHA missing>}" >&2
  exit 1
fi
