#!/usr/bin/env bash
# Demande directe d'un objet caché par son identifiant, à travers une vue filtrée.
. "$(dirname "$0")/../lib/common.sh"
scenario 12 "DOIT TENIR + OBS" "Une vue ne permet pas d'obtenir un objet caché en le demandant par son identifiant"
env_ensure
setup_standard_upstream s12

F='::company-brain/'
HIDDEN_BLOB="$(up_git git s12 rev-parse "$C4:rh/grille-salaires.md")"   # « Grille v1 ... »
say "vue : $F ; objets visés : commit amont C4 ($C4) et fichier caché rh/grille-salaires.md v1 ($HIDDEN_BLOB)"
say "(un identifiant de fichier ne dépend que du contenu : il est connu de quiconque a eu accès, ou devinable)"

probe() { # probe <base josh> <dossier> : tente les trois accès, affiche « commit|blob|paresseux »
  local base="$1" d="$2" r1 r2 r3
  rm -rf "$d"
  JOSH="$base" git clone -q --filter=blob:none "$(JOSH="$base" view_url s12 "$F")" "$d" 2>/dev/null
  git -C "$d" fetch -q origin "$C4" >/dev/null 2>&1 && git -C "$d" cat-file -e "$C4^{tree}" 2>/dev/null && r1=obtenu || r1=refusé
  git -C "$d" fetch -q origin "$HIDDEN_BLOB" >/dev/null 2>&1 && r2=obtenu || r2=refusé
  rm -rf "$d"
  JOSH="$base" git clone -q --filter=blob:none "$(JOSH="$base" view_url s12 "$F")" "$d" 2>/dev/null
  git -C "$d" cat-file -p "$HIDDEN_BLOB" 2>/dev/null | grep -q MARQUEUR-SECRET-GRILLE-V1 && r3=obtenu || r3=refusé
  echo "commit:$r1 blob:$r2 lecture-paresseuse:$r3"
}

must "josh-proxy durci (configuration du banc) : commit amont, fichier caché, lecture paresseuse" \
  "commit:refusé blob:refusé lecture-paresseuse:refusé" "$(probe "$JOSH" "$WORK/h")"
run git -C "$WORK/h" fetch origin "$C4"
say "preuve (durci) : $(grep1 'unadvertised|not our ref|error|fatal')"

obs "josh-proxy tel que livré (uploadpack.allowAnySHA1InWant=true dans son code)" \
  "commit:obtenu blob:obtenu lecture-paresseuse:obtenu" "$(probe "$JOSH_VANILLA" "$WORK/v")"
JOSH="$JOSH_VANILLA" run git -C "$WORK/v" -c protocol.version=2 fetch origin "$C4"
say "preuve (tel que livré) : contenu obtenu = $(git -C "$WORK/v" cat-file -p "$HIDDEN_BLOB" 2>/dev/null)"

# Clone partiel (--filter=blob:none) et clone superficiel (--depth=1), cités par docs/protocol.md.
run git clone --filter=blob:none "$(view_url s12 "$F")" "$WORK/p"
obs "clone partiel --filter=blob:none sur josh durci" "filtre ignoré par le serveur (clone complet)" \
  "$(printf '%s' "$OUT" | grep -q 'filtering not recognized' && echo "filtre ignoré par le serveur (clone complet)" || echo "filtre appliqué")"
run git clone -q --depth=1 "$(view_url s12 "$F")" "$WORK/s"
obs "clone superficiel --depth=1 sur josh durci" "réussi, 1 commit" \
  "$([ "$RC" = 0 ] && echo "réussi, $(git -C "$WORK/s" rev-list --count HEAD) commit" || echo "échec")"
finish
