#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
ORACLE="$ROOT/tests/oracle/josh/oracle.py"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-josh-self-test.XXXXXX")
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT INT TERM

before_containers=$(docker ps -a --format '{{.Names}}' | grep '^gitfacet-josh-oracle-' | sort || true)
before_tmp=$(find "${TMPDIR:-/tmp}" -maxdepth 1 -type d -name 'gitfacet-josh-oracle.*' -print 2>/dev/null | sort || true)

repo="$WORK/repo.git"
seed="$WORK/seed"
git init -q -b main "$seed"
git -C "$seed" config user.name "Josh Oracle"
git -C "$seed" config user.email oracle@example.invalid
commit() {
  local message=$1
  git -C "$seed" add -A
  GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z' \
    git -C "$seed" commit -qm "$message"
  git -C "$seed" rev-parse HEAD
}
mkdir -p "$seed/visible" "$seed/closed" "$seed/docs"
printf 'root\n' > "$seed/README.md"
printf 'v1\n' > "$seed/visible/public.txt"
printf 'private\n' > "$seed/closed/private.txt"
printf 'override\n' > "$seed/docs/override.txt"
printf 'version: 2\nclosed:\n  inherit: false\nfiles:\n  docs/override.txt: read\n' > "$seed/.permissions"
c1=$(commit 'initial visible closed files override')
printf 'v2\n' > "$seed/visible/public.txt"
c2=$(commit 'visible update')
printf 'move-source\n' > "$seed/visible/movable.txt"
c3=$(commit 'add retained move source')
git -C "$seed" mv visible/movable.txt closed/movable.txt
c4=$(commit 'git mv into closed folder')
printf 'grant: viewer\n' >> "$seed/.permissions"
c5=$(commit 'GRANT viewer access')
printf 'after-grant\n' > "$seed/closed/private.txt"
c6=$(commit 'closed update after GRANT')
printf 'revoke: viewer\n' >> "$seed/.permissions"
c7=$(commit 'REVOKE viewer access')

git clone -q --bare "$seed" "$repo"
# The no-splice period filter retains visible history through the move source, then exposes
# the later visible tree. A second view demonstrates a files: override and a closed folder.
cat > "$WORK/queries.json" <<EOF
[
  {"id":"visible","ref":"main","filter":"::visible/"},
  {"id":"files-override","ref":"main","filter":":[::visible/,::docs/override.txt]"},
  {"id":"grant-period","ref":"main","filter":":~(history=\"no-splice\")[:rev(<$c5:[::visible/],_:[::visible/,::closed/])]"},
  {"id":"masked-move","ref":"main","filter":":~(history=\"no-splice\")[:rev(<$c3:[::visible/],_:[::visible/])]"},
  {"id":"empty","ref":"main","filter":"::does-not-exist/"}
]
EOF
python3 "$ORACLE" --repo "$repo" --batch "$WORK/queries.json" > "$WORK/result.json" 2> "$WORK/oracle.log"
python3 - "$WORK/result.json" "$repo" <<'PY'
import json, sys
result = json.load(open(sys.argv[1], encoding='utf-8'))
by_id = {item['id']: item for item in result['results']}
assert set(by_id) == {'visible', 'files-override', 'grant-period', 'masked-move', 'empty'}
assert by_id['empty']['head_commit'] is None and by_id['empty']['commits'] == []
visible = by_id['visible']
assert visible['head_commit'] and len(visible['head_commit']) == 40
assert len(visible['commits']) == 4, visible
assert set(visible['commits'][-1]['files']) == {'visible/public.txt'}
assert all(set(c['files']) <= {'visible/public.txt', 'visible/movable.txt'} for c in visible['commits'])
files = by_id['files-override']
assert set(files['commits'][-1]['files']) == {'docs/override.txt', 'visible/public.txt'}
assert len(files['commits']) == 4
period = by_id['grant-period']
assert len(period['commits']) == 6
assert set(period['commits'][-1]['files']) == {'closed/movable.txt', 'closed/private.txt', 'visible/public.txt'}
assert 'closed/private.txt' not in by_id['masked-move']['commits'][-1]['files']
assert set(by_id['masked-move']['commits'][-1]['files']) == {'visible/public.txt'}
for item in result['results']:
    for commit in item['commits']:
        assert len(commit['tree_oid']) == 40
        assert len(commit['commit_oid']) == 40
print('oracle self-test assertions: PASS')
PY

after_containers=$(docker ps -a --format '{{.Names}}' | grep '^gitfacet-josh-oracle-' | sort || true)
after_tmp=$(find "${TMPDIR:-/tmp}" -maxdepth 1 -type d -name 'gitfacet-josh-oracle.*' -print 2>/dev/null | sort || true)
if [[ "$before_containers" != "$after_containers" ]]; then
  echo "orphaned Josh containers remain" >&2; diff -u <(printf '%s\n' "$before_containers") <(printf '%s\n' "$after_containers") >&2 || true; exit 1
fi
if [[ "$before_tmp" != "$after_tmp" ]]; then
  echo "orphaned oracle temp directories remain" >&2; diff -u <(printf '%s\n' "$before_tmp") <(printf '%s\n' "$after_tmp") >&2 || true; exit 1
fi
printf 'oracle self-test cleanup: PASS\n'
printf 'Josh image: pinned r26.08.28 digest\n'
