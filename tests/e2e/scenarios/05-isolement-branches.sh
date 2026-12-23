#!/usr/bin/env bash
# facet-engine unreachable from host; forged filter rejected; only main is advertised and served.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 05 "MUST HOLD" "facet-engine not exposed, forged filter or commit rejected; only main advertised (HEAD -> main), no other branch served, no tag on a hidden commit"
env_ensure
reset_depot
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

published() { "${COMPOSE[@]}" port "$1" "$2" 2>/dev/null | grep -E ':[1-9][0-9]*$' || true; }
must "FacetEngine: no port published on host" "" "$(published upstream 80)"
must "upstream: no port published on host" "" "$(published upstream 80)"
# The comparison gateway (09) stops itself in front of unhardened facet-engine: only verify that no
# service other than the gateways publishes a host port.
must "published ports in project: gateways only" "" \
  "$(docker ps --filter "label=com.docker.compose.project=$PROJECT" --format '{{.Label "com.docker.compose.service"}} {{.Ports}}' | grep -- '->' | awk '{print $1}' | grep -vE '^passerelle$' || true)"
must "forged filter in URL (…depot.git:/.git) -> 404" 404 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git:/.git/info/refs?service=git-upload-pack")"
must "forged commit in URL (…depot.git@<commit>.git) -> 404" 404 \
  "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git@$C4.git/info/refs?service=git-upload-pack")"
must "other upstream repository -> 404" 404 "$(code -u "$(basic_as etienne)" "$GATEWAY/private/other.git/info/refs?service=git-upload-pack")"
must "Git LFS -> 404" 404 "$(code -u "$(basic_as alice)" "$GATEWAY/private/depot.git/info/lfs/objects/batch")"

# Branch and tag upstream; the branch modifies the folder hidden from alice.
git -C "$SEED_DIR" checkout -q -b draft
write "$SEED_DIR/rh/direction/grille.md" "Draft salary grid MARQUEUR-SECRET-BRANCHE"
write "$SEED_DIR/dev/draft.md" "visible draft MARQUEUR-DEV-BRANCHE"
reset_tick 50; det_commit "$SEED_DIR" "draft: salary grid MSG-CACHE-BRANCHE" "Carole Petit" >/dev/null
up_push "$SEED_DIR" draft refs/heads/draft
git -C "$SEED_DIR" checkout -q main
# The tag points at a commit that only changes the hidden folder: nobody below may see it (ADR-031).
git -C "$SEED_DIR" tag v1 "$C4"; up_push "$SEED_DIR" v1 refs/tags/v1

# Advertised refs, including symbolic HEAD, over protocol v2 (default) and v0.
annonce() { git -c protocol.version="$2" ls-remote --symref "$(gw_url "$1")" | awk '$1 == "ref:" { print $3 "->" $2; next } { print $2 }' | tr '\n' ' ' | sed 's/ $//'; }
for who in alice etienne; do for v in 2 0; do
  must "$who, protocol v$v: only HEAD (-> main) and refs/heads/main advertised (design.md §3, D20)" \
    "HEAD->refs/heads/main HEAD refs/heads/main" "$(annonce "$who" "$v")"
done; done
# carole (local admin of rh/direction/, the only closed folder) sees the whole tree: unfiltered SHA.
must "carole (sees every folder): main advertised with upstream SHA" "$(up_git rev-parse main)" \
  "$(git ls-remote "$(gw_url carole)" refs/heads/main | cut -f1)"
run git clone -q --mirror "$(gw_url alice)" "$WORK/mirror"
must "alice: mirror clone succeeds, single ref received" "0 refs/heads/main" \
  "$RC $(git -C "$WORK/mirror" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//')"
must "alice: nothing from hidden folder" "" "$(list_markers "$WORK/mirror" 'MARQUEUR-SECRET|MSG-CACHE-GRILLE')"
must "alice: nothing from draft branch (neither visible content nor message)" "" \
  "$(list_markers "$WORK/mirror" 'MARQUEUR-DEV-BRANCHE|MSG-CACHE-BRANCHE')"
run git clone -q --mirror "$(gw_url etienne)" "$WORK/mirror-e"
must "etienne (repository admin): neither branch nor tag received" "refs/heads/main|" \
  "$(git -C "$WORK/mirror-e" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//')|$(list_markers "$WORK/mirror-e" 'MARQUEUR-DEV-BRANCHE')"
run git -C "$WORK/mirror" fetch origin draft
must "alice: git fetch origin draft -> refused (unknown ref)" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
say "evidence: $(grep1 "couldn't find|fatal")"
run git -C "$WORK/mirror" fetch origin "refs/tags/v1:refs/tags/v1"
must "alice: git fetch tag v1 -> refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
BR="$(up_git rev-parse draft)"
run git -C "$WORK/mirror-e" fetch origin "$BR"
must "etienne: commit on draft branch requested by SHA -> refused" "refused absent" \
  "$([ "$RC" != 0 ] && echo refused || echo accepted) $(git -C "$WORK/mirror-e" cat-file -e "$BR" 2>/dev/null && echo present || echo absent)"
finish
