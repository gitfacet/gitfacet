#!/usr/bin/env bash
# Stage 0 explorations on hardened josh-proxy r26.08.28 (questions a to f in README).
# Reproducible: starts upstream + josh (josh published on 127.0.0.1 by compose.explore.yaml,
# to query it directly), prints real commands and responses, tears everything down.
# Usage: tests/e2e/explorations.sh
set -u -o pipefail
export E2E_EXPLORE=1
. "$(dirname "$0")/lib/e2e.sh"
trap 'env_down; cleanup_work' EXIT
env_down
echo "Starting (upstream + hardened josh published for exploration)..."
"${COMPOSE[@]}" up -d --build --wait --quiet-pull upstream josh >"$WORK/up.log" 2>&1 || { cat "$WORK/up.log"; exit 3; }
resolve_ports
J="$JOSH"                                   # http://svc:token@127.0.0.1:<port>, direct josh
FD=':[::.org/,::**/.permissions]'           # "permission files only" filter
titre() { echo; echo "=== $*"; }
cmd() { echo "\$ $*"; }
# gq <query>: GraphQL POST to josh, compact JSON response.
gq() {
  local body; body="$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"
  curl -s -H 'content-type: application/json' --data-binary "{\"query\":\"$body\"}" "$J/~/graphql/private/depot.git" | tr -d '\n' | sed 's/  */ /g'
  echo
}
josh_fetches() { "${COMPOSE[@]}" logs --no-color josh 2>/dev/null | grep -c 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \['; }

setup_e2e
H="$(up_git rev-parse main)"
echo "upstream repo /private/depot.git, HEAD $H; commits C1..C5 = $C1 $C2 $C3 $C4 $C5"

titre "a. Original HEAD of main"
cmd "git ls-remote <josh>/private/depot.git      (unfiltered URL)"
git ls-remote "$J/private/depot.git"
cmd 'graphql { refs { name rev { hash } } }'
gq '{ refs { name rev { hash } } }'
cmd 'graphql { rev(at: "refs/heads/main") { hash } }'
gq '{ rev(at: "refs/heads/main") { hash } }'

titre "b. 'Permission files only' filter"
for f in '::**/.permissions' "$FD" '::*/.permissions' ':[::.org/,::.permissions]'; do
  cmd "graphql files of rev(at: H, filter: \"$f\")"
  gq "{ rev(at: \"$H\", filter: \"$f\") { hash files { path } } }"
done
cmd "git ls-remote <josh>/private/depot.git@<H>$FD.git      (URL pinned to H)"
git ls-remote "$J/private/depot.git@$H$(enc_filter "$FD").git"
rm -rf "$WORK/d1"; git clone -q "$J/private/depot.git@$H$(enc_filter "$FD").git" "$WORK/d1"
echo "pinned clone: files = $(files_of "$WORK/d1"); $(obj_count "$WORK/d1") objects, $(pack_bytes "$WORK/d1") pack bytes"
rm -rf "$WORK/d2"; git clone -q "$J/private/depot.git$(enc_filter "$FD").git" "$WORK/d2"
echo "unpinned clone: $(obj_count "$WORK/d2") objects, $(pack_bytes "$WORK/d2") bytes"

titre "c. GraphQL: what can be read"
cmd 'graphql introspection: types and fields (arguments in parentheses)'
curl -s -H 'content-type: application/json' --data-binary '{"query":"{ __schema { types { name fields { name args { name } } } } }"}' \
  "$J/~/graphql/private/depot.git" | jq -r '.data.__schema.types[] | select(.fields != null and (.name | startswith("__") | not))
    | "  \(.name): " + ([.fields[] | .name + (if (.args | length) > 0 then "(" + ([.args[].name] | join(",")) + ")" else "" end)] | join(" "))'
cmd 'text of a file at a revision, unfiltered'
gq "{ rev(at: \"$C2\") { file(path: \"rh/direction/.permissions\") { text } } }"
cmd "text of a file at a revision, with filter $FD (path inside the view)"
gq "{ rev(at: \"$H\", filter: \"$FD\") { file(path: \"rh/.permissions\") { text } } }"
cmd 'unfiltered history: IDs, changed files'
gq '{ rev(at: "refs/heads/main") { history(limit: 2) { hash summary changedFiles { from { path } to { path } } } } }'
cmd 'exact rename (git mv): how changedFiles represents it'
write "$SEED_DIR/rh/notes.md" "notes"; advance 30 "rh: notes" "Carole Petit" >/dev/null
git -C "$SEED_DIR" mv rh/notes.md rh/direction/notes.md; R="$(advance 31 "rh: moved notes" "Carole Petit")"
cmd "graphql rev(at: \"<id $R, new to josh>\")"
gq "{ rev(at: \"$R\") { hash } }"
cmd 'graphql rev(at: "refs/heads/main") history(limit: 1) changedFiles'
gq '{ rev(at: "refs/heads/main") { hash history(limit: 1) { summary changedFiles { from { path hash } to { path hash } } } } }'
echo "(no 'rename' field: one deletion and one addition; matching content hashes pair them)"
cmd 'history without limit argument'
gq '{ rev(at: "refs/heads/main") { history { summary } } }'

titre "d. Freshness: commit written directly upstream"
n0="$(josh_fetches)"
gq '{ rev(at: "refs/heads/main") { hash } }' >/dev/null
echo "one GraphQL query -> $(( $(josh_fetches) - n0 )) upstream fetch(es) in josh logs"
write "$SEED_DIR/dev/fraicheur.md" "fresh"; NEW="$(advance 40 "dev: freshness" "Bob Leroy")"
echo "new upstream HEAD: $NEW"
cmd 'graphql immediately after'; gq '{ rev(at: "refs/heads/main") { hash } }'
write "$SEED_DIR/dev/fraicheur.md" "fresh 2"; NEW2="$(advance 41 "dev: freshness 2" "Bob Leroy")"
cmd "unfiltered git ls-remote immediately after (HEAD $NEW2)"; git ls-remote "$J/private/depot.git" | head -1
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write\n# freshness 3'; NEW3="$(advance 42 "dev: permissions updated (freshness 3)" "Bob Leroy")"
cmd "git fetch of $FD view immediately after a commit changing dev/.permissions (HEAD $NEW3)"
git -C "$WORK/d2" fetch -q origin 2>&1; echo "latest commit in permissions view: $(git -C "$WORK/d2" log -1 --format=%s origin/main)"
n1="$(josh_fetches)"; git -C "$WORK/d2" fetch -q origin; n2="$(josh_fetches)"
echo "one git fetch (info/refs + upload-pack) -> $((n2 - n1)) upstream fetch(es)"
n1="$(josh_fetches)"; sleep 15; n2="$(josh_fetches)"
echo "15s with no request -> $((n2 - n1)) fetch(es) (no background polling)"
echo "requests that triggered a fetch (url.path in josh logs):"
"${COMPOSE[@]}" logs --no-color josh 2>/dev/null | grep 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \[' \
  | grep -oE 'url.path=[^ ]*' | sed -E 's/@[0-9a-f]{40}/@<H>/; s/%[0-9A-F]{2}//g' | sort | uniq -c

titre "e. Permission states with original IDs, in one GraphQL query"
Q="{ rev(at: \\\"refs/heads/main\\\") { hash rev(filter: \\\"$FD\\\") { history(limit: 1000) { summary rev(original: true) { hash } changedFiles { to { path } from { path } } } } } }"
cmd "graphql $Q"
gq "{ rev(at: \"refs/heads/main\") { hash rev(filter: \"$FD\") { history(limit: 1000) { summary rev(original: true) { hash } } } } }"
echo "upstream check (git log of permission files, original IDs):"
up_git log --format='%H %s' -- .org .permissions '*.permissions'

titre "f. First-pass cost"
mesure() { # mesure <label>: duration of full GraphQL query and permissions-view git fetch
  local t0 t1 i
  for i in 1 2 3; do
    t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    gq "{ rev(at: \"refs/heads/main\") { hash rev(filter: \"$FD\") { history(limit: 100000) { rev(original: true) { hash } files { path text } } } } }" >/dev/null
    t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    echo "$1 GraphQL run $i: $(echo "$t1 - $t0" | bc) s"
  done
  rm -rf "$WORK/f"; t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  git clone -q "$J/private/depot.git$(enc_filter "$FD").git" "$WORK/f"
  t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); echo "$1 permissions-view clone: $(echo "$t1 - $t0" | bc) s"
  t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); git -C "$WORK/f" fetch -q origin
  t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); echo "$1 no-op git fetch: $(echo "$t1 - $t0" | bc) s"
}
restart_josh() { "${COMPOSE[@]}" rm -sfv josh >/dev/null 2>&1; "${COMPOSE[@]}" up -d --wait josh >/dev/null 2>&1; resolve_ports; J="$JOSH"; }
restart_josh; mesure "small repo, cold josh:"; mesure "small repo, warm josh:"
echo "building bulk repo (seed_bulk, ~47 MiB, 250 commits) + rules..."
new_depot; rm -rf "$WORK/bulk"; seed_bulk "$WORK/bulk"
write "$WORK/bulk/.org/users.yaml" $'version: 2\nusers:\n  etienne:\n    admin: true\n    email: etienne@externe.example'
write "$WORK/bulk/.permissions" $'version: 2\ngrants:\n  "etienne": admin'
reset_tick 900; det_commit "$WORK/bulk" "rules" >/dev/null
up_push "$WORK/bulk"
restart_josh; mesure "bulk repo, cold josh:"; mesure "bulk repo, warm josh:"
rm -rf "$WORK/f2"; git clone -q "$J/private/depot.git@$(up_git rev-parse main)$(enc_filter "$FD").git" "$WORK/f2"
echo "bulk repo, pinned permissions view: $(obj_count "$WORK/f2") objects, $(pack_bytes "$WORK/f2") bytes"
echo; echo "Explorations complete."
