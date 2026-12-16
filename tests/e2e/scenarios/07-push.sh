#!/usr/bin/env bash
# git push through the gateway: accepted in folders where the identity has write permission
# (a repository admin everywhere except closed folders that don't grant him), refused elsewhere
# and off main, without leaking hidden paths;
# upstream always stays linear.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 07 "MUST HOLD" "git push: accepted where identity writes, refused elsewhere and off main, without leaks; linear upstream"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

# pousse <identity> <file> <ref>: fresh clone, one commit, push; sets RC and OUT.
pousse() {
  local who="$1" file="$2" ref="$3" dir="$WORK/p-$1-$(basename "$2" .md)"
  rm -rf "$dir"
  git clone -q "$(gw_url "$who")" "$dir"
  write "$dir/$file" "written by $who MARQUEUR-PUSH"
  git -C "$dir" add -A
  git -C "$dir" -c user.name="$who" -c user.email="$who@example.test" commit -qm "push by $who: $file"
  run git -C "$dir" push origin "HEAD:$ref"
}

must "receive-pack advertised to alice: 200" 200 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git/info/refs?service=git-receive-pack")"
must "receive-pack without identity: 401" 401 \
  "$(code "$GATEWAY/private/depot.git/info/refs?service=git-receive-pack")"

head0="$(up_git rev-parse main | tr -d '\r')"
pousse alice dev/new.md main
must "alice (@dev): push in dev/ accepted" 0 "$RC"
say "evidence: $(grep1 'main -> main|error|denied|refusé')"
must "upstream: dev/new.md written" "written by alice MARQUEUR-PUSH" "$(up_git show main:dev/new.md | tr -d '\r')"
must "upstream: one new commit, parent == previous HEAD" "$head0" "$(up_git rev-parse main^ | tr -d '\r')"

head1="$(up_git rev-parse main | tr -d '\r')"
pousse bob rh/new.md main
must "bob (outside rh/): push in rh/ refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
must "bob: git-acl denial reason displayed" "yes" "$(grep -Eq 'git-acl: (denied:|refusé :)' <<<"$OUT" && echo yes || echo no)"
must "bob: no hidden path leaked" "" "$(printf '%s\n' "$OUT" | grep -Eo 'grille|direction|MARQUEUR-SECRET' || true)"
say "evidence: $(grep1 'git-acl: (denied:|refusé :)')"
must "upstream unchanged after refusal" "$head1" "$(up_git rev-parse main | tr -d '\r')"

pousse etienne rh/new.md main
must "etienne (repository admin): push in rh/ accepted" 0 "$RC"
must "upstream: rh/new.md written" "written by etienne MARQUEUR-PUSH" \
  "$(up_git show main:rh/new.md | tr -d '\r')"

# A repository admin has no override in a closed folder that doesn't grant him (ADR-019).
head_admin="$(up_git rev-parse main | tr -d '\r')"
pousse etienne rh/direction/new.md main
must "etienne (repository admin): push in rh/direction/ (inherit: false, not granted) refused" "refused" \
  "$([ "$RC" != 0 ] && echo refused || echo accepted)"
must "etienne: refused as unauthorized" "yes" "$(grep -Eq 'rh/direction/new.md: (unauthorized|non-autorise)' <<<"$OUT" && echo yes || echo no)"
must "upstream unchanged after etienne's refusal" "$head_admin" "$(up_git rev-parse main | tr -d '\r')"

head2="$(up_git rev-parse main | tr -d '\r')"
pousse alice dev/branch.md refs/heads/hack
must "alice: push off main refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
must "upstream: only main branch" "main" "$(up_git for-each-ref --format='%(refname:short)' refs/heads | tr -d '\r')"
must "upstream unchanged after off-main push" "$head2" "$(up_git rev-parse main | tr -d '\r')"
must "upstream: linear history (no merges)" "0" "$(up_git rev-list --merges main | tr -d '\r' | grep -c . || true)"
finish
