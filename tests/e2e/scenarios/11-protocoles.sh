#!/usr/bin/env bash
# Opérations courantes de git par la passerelle, en protocole v2 (défaut de git) et v0 :
# ls-remote, clone, clone superficiel, fetch après un nouveau commit, pull, demande compressée.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 11 "DOIT TENIR" "Protocoles v2 et v0 : ls-remote, clone, clone --depth 1, fetch après commit, pull, demande gzip ; seule main, vue exacte"
env_ensure
reset_depot
VUE_ALICE=".org/admins.yaml .org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/politique-rh.md"
CACHE='MARQUEUR-SECRET|MARQUEUR-DIRECTION-PERMS|MSG-CACHE'
refs_of() { git -C "$1" for-each-ref --format='%(refname)' | tr '\n' ' ' | sed 's/ $//'; }

for v in 2 0; do
  g() { git -c protocol.version=$v "$@"; }
  P="v$v"
  # ls-remote : HEAD symbolique vers main, et main.
  must "$P ls-remote --symref" "ref: refs/heads/main HEAD|HEAD|refs/heads/main" \
    "$(g ls-remote --symref "$(gw_url alice)" | awk -F'\t' '$1 ~ /^ref:/ { print $1 " " $2; next } { print $2 }' | tr '\n' '|' | sed 's/|$//')"
  # clone complet.
  d="$WORK/$P-clone"; run g clone -q "$(gw_url alice)" "$d"
  must "$P clone : réussi, branche main extraite, vue exacte" "0 main $VUE_ALICE" \
    "$RC $(git -C "$d" rev-parse --abbrev-ref HEAD 2>&1) $(files_of "$d")"
  must "$P clone : références reçues = main seule" "refs/heads/main refs/remotes/origin/HEAD refs/remotes/origin/main" "$(refs_of "$d")"
  must "$P clone : aucun objet caché" "" "$(list_markers "$d" "$CACHE")"
  # clone superficiel.
  s="$WORK/$P-shallow"; run g clone -q --depth 1 "$(gw_url alice)" "$s"
  must "$P clone --depth 1 : réussi, un seul commit, même tête que le clone complet" "0 1 $(git -C "$d" rev-parse HEAD)" \
    "$RC $(git -C "$s" rev-list --count HEAD 2>&1) $(git -C "$s" rev-parse HEAD 2>&1)"
  # nouveau commit visible, puis fetch et pull.
  write "$SEED_DIR/dev/choix-tech.md" "ADR $P MARQUEUR-DEV-$P"
  advance $((40 + v)) "dev: ADR $P" "Bob Leroy" >/dev/null
  run g -C "$d" fetch origin
  must "$P fetch après un commit visible : origin/main avance d'un commit" "0 1" \
    "$RC $(git -C "$d" rev-list --count HEAD..origin/main 2>&1)"
  run g -C "$s" fetch --depth 1 origin
  must "$P fetch --depth 1 d'un clone superficiel" "0 ADR $P MARQUEUR-DEV-$P" "$RC $(git -C "$s" show origin/main:dev/choix-tech.md 2>&1)"
  run g -C "$d" pull -q --ff-only
  must "$P pull --ff-only : contenu du nouveau commit, rien de caché" "0 ADR $P MARQUEUR-DEV-$P|" \
    "$RC $(cat "$d/dev/choix-tech.md" 2>&1)|$(list_markers "$d" "$CACHE")"
  must "$P après fetch et pull : toujours main seule" "refs/heads/main refs/remotes/origin/HEAD refs/remotes/origin/main" "$(refs_of "$d")"
done

# Demande d'objets compressée (Content-Encoding: gzip) : git compresse une demande de plus de
# 1 Kio. 60 commits locaux non poussés donnent assez de lignes « have ».
d="$WORK/v2-clone"
git -C "$d" checkout -q -b locale
for i in $(seq 1 60); do git -C "$d" commit -q --allow-empty -m "local $i"; done
git -C "$d" checkout -q main
write "$SEED_DIR/dev/choix-tech.md" "ADR gzip MARQUEUR-DEV-GZIP"
advance 50 "dev: ADR gzip" "Bob Leroy" >/dev/null
OUT="$(GIT_TRACE_CURL=1 GIT_TRACE_CURL_NO_DATA=1 git -C "$d" fetch origin 2>&1)"; RC=$?
must "fetch avec demande compressée : réussi, nouveau commit reçu" "0 ADR gzip MARQUEUR-DEV-GZIP" \
  "$RC $(git -C "$d" show origin/main:dev/choix-tech.md 2>&1)"
must "la demande d'objets est bien partie compressée (Content-Encoding: gzip)" "oui" \
  "$(printf '%s\n' "$OUT" | grep -qi 'Send header: Content-Encoding: gzip' && echo oui || echo non)"
finish
