#!/usr/bin/env bash
# Mesure : premier clone après démarrage à vide de josh-proxy, dépôt d'environ 50 Mo.
. "$(dirname "$0")/../lib/common.sh"
scenario 11 "OBSERVATION" "Temps du premier clone après démarrage à vide sur un dépôt de ~50 Mo (mesure, sans seuil)"
env_ensure

# Dépôt gonflé : 250 commits, chacun ajoute ou remplace un fichier aléatoire de 200 Ko
# (contenu non compressible, donc non déterministe : seuls les temps sont relevés).
new_upstream git s11
S="$WORK/s11"; git init -q "$S"
{
  i=1
  while [ "$i" -le 250 ]; do
    printf 'commit refs/heads/main\ncommitter Gen <gen@exemple.invalid> %d +0000\ndata <<FIN\nbulk %d\nFIN\n' $((1767225600 + i * 60)) "$i"
    printf 'M 100644 inline bulk/d%d/f%d.bin\ndata 200000\n' $((i % 10)) $((i % 25))
    head -c 200000 /dev/urandom; printf '\n'
    if [ $((i % 10)) -eq 0 ]; then
      printf 'M 100644 inline company-brain/SKILL.md\ndata <<FIN\nskill %d\nFIN\n' "$i"
    fi
    i=$((i + 1))
  done
} | git -C "$S" fast-import --quiet
git -C "$S" push -q "$UPSTREAM/git/s11.git" main
say "dépôt amont : $(git -C "$S" rev-list --count main) commits, $(( $(pack_bytes "$S") / 1048576 )) Mio de pack"

TIMEFORMAT='%R'
timed_clone() { # timed_clone <filtre> <dossier> → affiche la durée en secondes
  rm -rf "$2"
  { time git clone -q "$(view_url s11 "$1")" "$2" >/dev/null 2>&1; } 2>&1
}
V1=':[::company-brain/,::bulk/d1/]'
V2=':[::company-brain/,::bulk/d2/]'
josh_restart_clean
t_cold="$(timed_clone "$V1" "$WORK/c1")"
ok1="$(git -C "$WORK/c1" rev-parse -q --verify HEAD >/dev/null && echo réussi || echo échec)"
t_warm="$(timed_clone "$V1" "$WORK/c2")"
t_other="$(timed_clone "$V2" "$WORK/c3")"
t_full="$(timed_clone ':/' "$WORK/c4")"
say "premier clone après démarrage à vide (miroir + filtrage) : ${t_cold} s — vue $V1"
say "même vue, josh chaud                                    : ${t_warm} s"
say "autre vue, miroir chaud mais filtre jamais calculé        : ${t_other} s — vue $V2"
say "vue complète :/ (josh chaud)                             : ${t_full} s"
say "taille de la vue $V1 : $(( $(pack_bytes "$WORK/c1") / 1024 )) Kio, $(git -C "$WORK/c1" rev-list --count HEAD) commits"
obs "premier clone à froid sur ~50 Mo" "réussi" "$ok1"
finish
