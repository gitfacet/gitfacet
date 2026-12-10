#!/usr/bin/env bash
# Direct request for a hidden object by its SHA through a filtered view.
. "$(dirname "$0")/../lib/common.sh"
scenario 12 "MUST HOLD + OBS" "A view does not allow fetching a hidden object by requesting its SHA"
env_ensure
setup_standard_upstream s12

F='::company-brain/'
HIDDEN_BLOB="$(up_git git s12 rev-parse "$C4:rh/grille-salaires.md")"   # "Salary scale v1 ..."
say "view: $F; targeted objects: upstream commit C4 ($C4) and hidden file rh/grille-salaires.md v1 ($HIDDEN_BLOB)"
say "(a blob ID depends only on its content: it is known to anyone who once had access, or guessable)"

probe() { # probe <josh base> <dir>: tries all three accesses, prints "commit|blob|lazy"
  local base="$1" d="$2" r1 r2 r3
  rm -rf "$d"
  JOSH="$base" git clone -q --filter=blob:none "$(JOSH="$base" view_url s12 "$F")" "$d" 2>/dev/null
  git -C "$d" fetch -q origin "$C4" >/dev/null 2>&1 && git -C "$d" cat-file -e "$C4^{tree}" 2>/dev/null && r1=obtained || r1=denied
  git -C "$d" fetch -q origin "$HIDDEN_BLOB" >/dev/null 2>&1 && r2=obtained || r2=denied
  rm -rf "$d"
  JOSH="$base" git clone -q --filter=blob:none "$(JOSH="$base" view_url s12 "$F")" "$d" 2>/dev/null
  git -C "$d" cat-file -p "$HIDDEN_BLOB" 2>/dev/null | grep -q MARQUEUR-SECRET-GRILLE-V1 && r3=obtained || r3=denied
  echo "commit:$r1 blob:$r2 lazy-read:$r3"
}

must "hardened josh-proxy (harness config): upstream commit, hidden blob, lazy read" \
  "commit:denied blob:denied lazy-read:denied" "$(probe "$JOSH" "$WORK/h")"
run git -C "$WORK/h" fetch origin "$C4"
say "evidence (hardened): $(grep1 'unadvertised|not our ref|error|fatal')"

obs "stock josh-proxy (uploadpack.allowAnySHA1InWant=true in its code)" \
  "commit:obtained blob:obtained lazy-read:obtained" "$(probe "$JOSH_VANILLA" "$WORK/v")"
JOSH="$JOSH_VANILLA" run git -C "$WORK/v" -c protocol.version=2 fetch origin "$C4"
say "evidence (stock): obtained content = $(git -C "$WORK/v" cat-file -p "$HIDDEN_BLOB" 2>/dev/null)"

# Partial clone (--filter=blob:none) and shallow clone (--depth=1), referenced by docs/protocol.md.
run git clone --filter=blob:none "$(view_url s12 "$F")" "$WORK/p"
obs "partial clone --filter=blob:none on hardened josh" "filter ignored by server (full clone)" \
  "$(printf '%s' "$OUT" | grep -q 'filtering not recognized' && echo "filter ignored by server (full clone)" || echo "filter applied")"
run git clone -q --depth=1 "$(view_url s12 "$F")" "$WORK/s"
obs "shallow clone --depth=1 on hardened josh" "ok, 1 commit" \
  "$([ "$RC" = 0 ] && echo "ok, $(git -C "$WORK/s" rev-list --count HEAD) commit" || echo "fail")"
finish
