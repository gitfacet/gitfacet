#!/usr/bin/env bash
# Each identity clones through the gateway using only its name and receives its exact view,
# computed by the gateway from the permission files (no filter is written here).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 01 "MUST HOLD + OBS" "Six identities clone through the gateway: exact view, no hidden objects, hidden object refused by SHA"
env_ensure
reset_depot

# vue <identity> <expected files> <forbidden markers regex>
vue() {
  local who="$1" want="$2" bad="$3" dir="$WORK/v-$1"
  run git clone -q "$(gw_url "$who")" "$dir"
  must "$who: clone" 0 "$RC"
  must "$who: view files" "$want" "$(files_of "$dir")"
  [ -n "$bad" ] && must "$who: no hidden objects (contents, paths, messages)" "" "$(list_markers "$dir" "$bad")"
  say "$who: filter computed by gateway = $(last_filter "$who")"
}
CACHE_DIRECTION='MARQUEUR-SECRET-GRILLE|MARQUEUR-DIRECTION-PERMS|MSG-CACHE-GRILLE|grille\.md'
# etienne is a repository admin (admin in the root .permissions) but rh/direction/ doesn't inherit
# and doesn't grant him: he doesn't see it (ADR-019), so his view is filtered too.
vue etienne ".org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .org/users.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/politique-rh.md" "$CACHE_DIRECTION"
must "etienne (repository admin): filtered view, HEAD differs from upstream" "differs" \
  "$([ "$(up_git rev-parse main | tr -d '\r')" != "$(git -C "$WORK/v-etienne" rev-parse HEAD)" ] && echo differs || echo same)"
vue alice ".org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .org/users.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/politique-rh.md" "$CACHE_DIRECTION"
vue carole ".org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .org/users.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/direction/.permissions rh/direction/grille.md rh/politique-rh.md" ""
vue bob "company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md" \
  "$CACHE_DIRECTION|MARQUEUR-POLITIQUE|MARQUEUR-RH-PERMS|MARQUEUR-PERMS-RACINE|users\.yaml"
# agent-brain: the oidc identity module only resolves humans (identifier without agent- prefix);
# an agent receives no identity. Agent format TBD: recorded as a spec gap.
ecart "named agent in permissions: reads its directory (identity, agents)" "agent-brain reads company-brain/" \
  "token for agent-brain@acme.test -> HTTP $(curl -s -o /dev/null -w '%{http_code}' -u "$(basic_as agent-brain)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "bob: commit message touching only rh/ is absent" "" \
  "$(all_messages "$WORK/v-bob" | grep -E 'rh: policy' || true)"
obs "alice: mixed commit message (visible rh/ + hidden rh/direction/) kept as-is" "MSG-MIXTE-C2" \
  "$(list_markers "$WORK/v-alice" 'MSG-MIXTE-C2' | sed 's/ $//')"

# Hidden object requested by SHA through the gateway (hardened facet-engine).
SECRET="$(up_git rev-parse main:rh/direction/grille.md)"
run git -C "$WORK/v-alice" fetch -q origin "$SECRET"
must "alice: hidden blob requested by SHA through gateway -> refused" "refused" \
  "$([ "$RC" != 0 ] && echo refused || echo "obtained")"
must "alice: hidden blob is absent from local repo" "absent" \
  "$(git -C "$WORK/v-alice" cat-file -e "$SECRET" 2>/dev/null && echo present || echo absent)"
say "evidence: $(grep1 'not our ref|error|fatal')"

# Shape gaps vs. MVP specification (recorded, not fixed here).
ecart "hidden path written with trailing slash in exclusion (D23)" ":exclude[::rh/direction] (no trailing slash)" "$(last_filter alice)"
ecart ".org/ readable by every human (permission resolution, '.org/ permissions')" \
  "bob (human outside @employes) sees .org/" "bob does not see .org/: $(files_of "$WORK/v-bob" | grep -c '\.org/' || true) files"
ecart "agent never reads .org/, @all excludes agents" "agent concept (.org/agents.yaml)" \
  "no agent concept: agent-brain is treated like any name and would receive .org/ if listed in employes.yaml"
filter_shape() {
  local logs
  logs="$(gw_logs)" || { echo "gateway logs unreadable"; return; }
  if grep -q 'rev(' <<<"$logs"; then echo "contains :rev"; else echo "static filter, no :rev"; fi
}
obs "generated filter shape (HEAD rules only, applied to full history)" \
  "static filter, no :rev" "$(filter_shape)"
finish
