#!/usr/bin/env bash
# Coût d'une restriction de dossier pour les copies existantes : un dossier ouvert depuis
# le début de l'historique devient caché ; chaque ancien lecteur voit son historique réécrit.
. "$(dirname "$0")/../lib/common.sh"
scenario 22 "OBSERVATION" "Restreindre un dossier présent depuis le début, sur ~47 Mio / 250 commits : temps, octets, réalignement et nettoyage des copies existantes (mesure, sans seuil)"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

TIMEFORMAT='%R'   # temps en secondes : ordre de grandeur sur la machine locale, réseau non compris
ko() { echo "$(( $1 / 1024 )) Kio"; }
# Dépôt gonflé : petit/ porte ~10 % du contenu, gros/ ~90 % (voir seed_bulk).
new_upstream git s22
S="$WORK/s22"; seed_bulk "$S"
git -C "$S" push -q "$UPSTREAM/git/s22.git" main
size_of() { git -C "$S" rev-list --objects main | awk -v p="$1/" 'index($2,p)==1{print $1}' |
  git -C "$S" cat-file --batch-check='%(objectsize)' | awk '{s+=$1} END{print s+0}'; }
say "dépôt amont : $(git -C "$S" rev-list --count main) commits, $(( $(pack_bytes "$S") / 1048576 )) Mio de pack ; contenu de petit/ : $(( $(size_of petit) / 1048576 )) Mio, de gros/ : $(( $(size_of gros) / 1048576 )) Mio (1 Mio = 1 048 576 octets)"

# Copie existante de la vue complète (tout lisible).
BASE="$WORK/base"
t_full="$( { time git clone -q "$(view_url s22 ':/')" "$BASE" >/dev/null 2>&1; } 2>&1 )"
old_head="$(git -C "$BASE" rev-parse HEAD)"
say "copie existante (vue complète :/) : clone en ${t_full} s, $(ko "$(pack_bytes "$BASE")"), $(git -C "$BASE" rev-list --count HEAD) commits"
copy() { rm -rf "$2"; cp -a "$BASE" "$2"; git -C "$2" remote set-url origin "$(view_url s22 "$1")"; }
timed_fetch() { # timed_fetch <dépôt> → durée ; sortie de git dans $WORK/fetch.out
  { time git -C "$1" fetch origin >"$WORK/fetch.out" 2>&1; } 2>&1; }

measure() { # measure <dossier caché> <libellé>
  local dir="$1" F=":exclude[::$1]" a="$WORK/$1-a" b="$WORK/$1-b" c="$WORK/$1-neuf" o0 b0 t1 t2 t3
  say "--- cas $2 : nouveau filtre $F"
  copy "$F" "$a"; copy "$F" "$b"
  o0="$(obj_count "$a")"; b0="$(pack_bytes "$a")"
  t1="$(timed_fetch "$a")"
  must "$dir : git fetch de la copie existante = mise à jour forcée" "forced update" \
    "$(grep -o 'forced update' "$WORK/fetch.out" | head -1)"
  must "$dir : dossier absent de la nouvelle vue (arbre de tête et tous les objets atteignables)" "0 0" \
    "$(git -C "$a" ls-tree --name-only origin/main | grep -cx "$dir") $(git -C "$a" rev-list --objects origin/main | awk 'NF>1{print $2}' | grep -c "^$dir/")"
  local objs=$(( $(obj_count "$a") - o0 )) bytes=$(( $(pack_bytes "$a") - b0 ))
  t2="$(timed_fetch "$b")"
  t3="$( { time git clone -q "$(view_url s22 "$F")" "$c" >/dev/null 2>&1; } 2>&1 )"
  local gone new total common
  gone="$(git -C "$a" rev-list --count "$old_head" --not origin/main)"
  new="$(git -C "$a" rev-list --count origin/main --not "$old_head")"
  total="$(git -C "$a" rev-list --count origin/main)"
  common="$(git -C "$a" merge-base "$old_head" origin/main 2>/dev/null | xargs -I{} git -C "$a" log -1 --format=%s {} 2>/dev/null)"
  say "fetch copie existante, vue jamais calculée par josh : ${t1} s, ${objs} objets, $(ko "$bytes")"
  say "fetch d'une autre copie, josh chaud                  : ${t2} s"
  say "clone neuf de la nouvelle vue (josh chaud)           : ${t3} s, $(obj_count "$c") objets, $(ko "$(pack_bytes "$c")")"
  say "identifiants : ${new} commits sur ${total} ont un nouvel identifiant, ${gone} anciens disparaissent ; dernier commit commun : ${common:-aucun}"
  ROW="$(printf '%-6s | %6ss | %6ss | %5s obj, %-9s | %6ss, %-9s | %3s/%-3s' "$dir" "$t1" "$t2" "$objs" "$(ko "$bytes")" "$t3" "$(ko "$(pack_bytes "$c")")" "$new" "$total")"
  # Place disque : l'ancien contenu reste tant que la copie n'est pas nettoyée.
  git -C "$a" reset -q --hard origin/main
  local p0 p1; p0="$(pack_bytes "$a")"
  git -C "$a" reflog expire --expire=now --all; git -C "$a" gc -q --prune=now
  p1="$(pack_bytes "$a")"
  say "place disque de la copie : $(ko "$p0") après reset --hard, $(ko "$p1") après reflog expire + gc --prune=now ; dossier encore sur disque avant nettoyage : $([ "$p0" -gt "$p1" ] && echo oui || echo non)"
  DISK="$(ko "$p0") → $(ko "$p1")"
  obs "$dir : contenu caché encore présent après fetch + reset --hard, retiré par reflog expire + gc --prune=now" \
    "présent puis retiré" "$([ "$(git -C "$b" cat-file -e "$old_head:$dir" 2>/dev/null; echo $?)" = 0 ] && echo présent || echo absent) puis $(git -C "$a" cat-file -e "$old_head" 2>/dev/null && echo "encore là" || echo retiré)"
}

measure petit "petite part (~10 %)"; ROW_P="$ROW"; DISK_P="$DISK"
measure gros "grande part (~90 %)"; ROW_G="$ROW"; DISK_G="$DISK"
say ""
say "dossier | fetch froid | fetch chaud | reçu par le fetch    | clone neuf          | nouveaux id"
say "$ROW_P"
say "$ROW_G"
say "disque de la copie (avant → après nettoyage) : petit $DISK_P ; gros $DISK_G"

# ======================= Réalignement d'une copie existante =======================
F=':exclude[::petit]'
# (1) Sans commit local.
R1="$WORK/r1"; copy "$F" "$R1"
git -C "$R1" fetch -q origin; git -C "$R1" reset -q --hard origin/main
obs "(1) sans commit local : git fetch puis git reset --hard origin/main" "aligné, arbre propre" \
  "$([ "$(git -C "$R1" rev-parse HEAD)" = "$(git -C "$R1" rev-parse origin/main)" ] && echo aligné || echo "non aligné"), $([ -z "$(git -C "$R1" status --porcelain)" ] && echo "arbre propre" || echo "arbre sale")"

# (2) Commit local non envoyé qui touche un fichier resté visible.
R2="$WORK/r2"; copy ':/' "$R2"
write "$R2/company-brain/SKILL.md" "Skill locale non envoyée MARQUEUR-LOCAL-VISIBLE"
reset_tick 400; client_commit "$R2" "bob: skill locale" "Bob Leroy" >/dev/null
git -C "$R2" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R2" pull --rebase origin main
obs "(2) commit local sur un fichier visible : git pull --rebase" \
  "réussi : 1 commit rejoué sur la nouvelle vue, petit/ absent" \
  "$([ "$RC" = 0 ] && echo réussi || echo "échec ($RC)") : $(git -C "$R2" rev-list --count origin/main..HEAD) commit rejoué sur la nouvelle vue, $(git -C "$R2" ls-tree --name-only HEAD | grep -qx petit && echo "petit/ PRÉSENT" || echo "petit/ absent")"
say "preuve : $(grep1 'Successfully rebased|CONFLICT|fatal' | sed 's/.*Successfully/Successfully/')"
before="$(up_git git s22 rev-parse main)"
run git -C "$R2" push origin HEAD:main
git -C "$R2" fetch -q origin
obs "(2) push après pull --rebase : accepté, seul company-brain/SKILL.md change dans l'amont, sans divergence" \
  "0 company-brain/SKILL.md aligné" \
  "$RC $(up_git git s22 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $([ "$(git -C "$R2" rev-parse HEAD)" = "$(git -C "$R2" rev-parse origin/main)" ] && echo aligné || echo divergent)"
# Variante : git pull sans option, puis le recours manuel.
R2b="$WORK/r2b"; copy ':/' "$R2b"
write "$R2b/notes/bob-2b.md" "Note locale 2 bis"
reset_tick 401; client_commit "$R2b" "bob: note locale 2 bis" "Bob Leroy" >/dev/null
git -C "$R2b" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R2b" pull origin main
obs "(2 bis) même cas, git pull sans option et sans réglage pull.rebase" "refusé (Need to specify how to reconcile divergent branches)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Need to specify how to reconcile divergent branches' && echo "refusé (Need to specify how to reconcile divergent branches)" || echo "code $RC : $(grep1 'fatal|Merge|Fast' | cut -c1-80)")"
# Avec le réglage pull.rebase true (recommandé par docs/protocol.md), git pull sans option
# rebase : il se comporte comme git pull --rebase. Essai sur une copie à part.
R2c="$WORK/r2c"; rm -rf "$R2c"; cp -a "$R2b" "$R2c"
run git -C "$R2c" -c pull.rebase=true pull origin main
obs "(2 ter) même cas, git pull sans option avec pull.rebase true" "réussi : 1 commit rejoué" \
  "$([ "$RC" = 0 ] && echo réussi || echo "échec ($RC)") : $(git -C "$R2c" rev-list --count origin/main..HEAD) commit rejoué"
run git -C "$R2b" pull --no-rebase origin main
obs "(2 bis) git pull --no-rebase (fusion)" "refusé (refusing to merge unrelated histories)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'refusing to merge unrelated histories' && echo "refusé (refusing to merge unrelated histories)" || echo "code $RC : $(grep1 'fatal|Merge' | cut -c1-80)")"
run git -C "$R2b" rebase --onto origin/main "$old_head" main
obs "(2 bis) recours sans pull --rebase : git rebase --onto origin/main <ancienne tête distante> main" "réussi : 1 commit rejoué" \
  "$([ "$RC" = 0 ] && echo réussi || echo "échec ($RC)") : $(git -C "$R2b" rev-list --count origin/main..HEAD) commit rejoué"

# (3) Commit local qui touche le dossier désormais caché.
R3="$WORK/r3"; copy ':/' "$R3"
write "$R3/petit/f1.bin" "modification locale MARQUEUR-LOCAL-CACHE"
write "$R3/notes/bob-3.md" "Note locale 3"
reset_tick 402; client_commit "$R3" "bob: petit et note" "Bob Leroy" >/dev/null
git -C "$R3" remote set-url origin "$(view_url s22 "$F")"
run git -C "$R3" pull --rebase origin main
OUT="$(printf '%s' "$OUT" | tr '\r' '\n')"
obs "(3) commit local qui touche le dossier caché : git pull --rebase" \
  "échec : conflit modification/suppression sur petit/f1.bin (seul conflit)" \
  "$([ "$RC" != 0 ] && echo "échec : " || echo "réussi : ")$(printf '%s' "$OUT" | grep 'CONFLICT' | sed 's/CONFLICT (modify\/delete): \([^ ]*\).*/conflit modification\/suppression sur \1/' | tr '\n' ';' | sed 's/;$//')$(printf '%s' "$OUT" | grep -c CONFLICT | awk '$1==1{print " (seul conflit)"}')"
say "preuve : $(grep1 'CONFLICT' | cut -c1-110)"
# Suite retenue : sauver le commit en correctif, abandonner le rebase, se réaligner, puis
# rejouer seulement la partie visible.
git -C "$R3" rebase --abort >/dev/null 2>&1
git -C "$R3" format-patch -q --binary -1 -o "$WORK/correctifs" HEAD >/dev/null
git -C "$R3" reset -q --hard origin/main
run git -C "$R3" apply --index --exclude='petit/*' "$WORK"/correctifs/*.patch
obs "(3) format-patch -1, rebase --abort, reset --hard origin/main, apply --index --exclude='petit/*' : partie visible récupérée" \
  "0 notes/bob-3.md" "$RC $(git -C "$R3" diff --cached --name-only | tr '\n' ' ' | sed 's/ $//')"
reset_tick 403; client_commit "$R3" "bob: note locale 3 (partie visible)" "Bob Leroy" >/dev/null
before="$(up_git git s22 rev-parse main)"; petit_before="$(up_git git s22 rev-parse main:petit)"
run git -C "$R3" push origin HEAD:main
obs "(3) puis commit et push : seul notes/bob-3.md change dans l'amont, petit/ intact" \
  "0 notes/bob-3.md $petit_before" \
  "$RC $(up_git git s22 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $(up_git git s22 rev-parse main:petit)"
finish
