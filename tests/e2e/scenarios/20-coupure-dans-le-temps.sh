#!/usr/bin/env bash
# Coupure dans le temps (design.md §7) : plusieurs octrois et restrictions, clones de plusieurs
# personnes, vérification commit par commit ; vues stables ; fetch ordinaire après un octroi ;
# durées de git ls-remote et git clone avec et sans période.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 20 "DOIT TENIR" "Coupure dans le temps : aucun commit d'une vue ne montre un chemin illisible à ce commit ou à la tête ; vues des autres inchangées ; fetch ordinaire après un octroi"
env_ensure
reset_depot
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
timed() { local t0; t0=$(now_ms); "$@" >/dev/null 2>&1; echo $(( $(now_ms) - t0 )); }
mediane() { printf '%s\n' "$@" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
tick_of() { echo $(( ($(git -C "$SEED_DIR" log -1 --format=%ct "$1") - 1767225600) / 60 )); }
head_of() { git ls-remote "$(gw_url "$1")" refs/heads/main 2>/dev/null | cut -c1-40; }
perms() { # perms <dossier> <lignes de grants…> : .permissions sans héritage
  local d="$1"; shift
  write "$SEED_DIR/$d/.permissions" "$(printf 'version: 2\ninherit: false\ngrants:\n'; printf '  %s\n' "$@")"
}

# --- Avant tout changement : clones de référence (vues sans période).
for u in alice bob carole claire; do
  run git clone -q "$(gw_url "$u")" "$WORK/avant-$u"; must "$u : clone avant les changements" 0 "$RC"
done
h0_alice="$(head_of alice)"; h0_bob="$(head_of bob)"

# --- G1 : octroi de rh/direction/ à claire.
perms rh/direction '"@rh-directors": admin' 'claire: read' '# MARQUEUR-DIRECTION-PERMS'
G1="$(advance 10 "direction: lecture pour claire" "Carole Petit")"
must "vues stables : la tête d'alice ne bouge pas après l'octroi à claire" "$h0_alice" "$(head_of alice)"
must "vues stables : la tête de bob ne bouge pas après l'octroi à claire" "$h0_bob" "$(head_of bob)"

# Fetch ordinaire de claire (clone fait avant l'octroi).
old="$(git -C "$WORK/avant-claire" rev-parse HEAD)"
run git -C "$WORK/avant-claire" fetch origin
must "fetch de claire après l'octroi : sans mise à jour forcée" "non" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo oui || echo non)"
must "fetch de claire après l'octroi : l'ancienne tête est ancêtre de la nouvelle" "oui" \
  "$(git -C "$WORK/avant-claire" merge-base --is-ancestor "$old" origin/main && echo oui || echo non)"
run git -C "$WORK/avant-claire" merge -q --ff-only origin/main; must "git pull --ff-only de claire après l'octroi" 0 "$RC"
nc="$(git -C "$WORK/avant-claire" rev-list --count "$old..origin/main")"
no="$(git -C "$WORK/avant-claire" rev-list --objects "$old..origin/main" | wc -l | tr -d ' ')"
say "reçu par ce fetch : $nc commit(s), $no objet(s) : $(git -C "$WORK/avant-claire" rev-list --objects "$old..origin/main" | awk 'NF>1{print $2}' | sort | tr '\n' ' ')"
must "fetch de claire après l'octroi : rh/direction/grille.md présent" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" "$(cat "$WORK/avant-claire/rh/direction/grille.md" 2>&1)"
say "filtre de claire après l'octroi : $(last_filter claire)"

# --- Suite de changements.
write "$SEED_DIR/rh/direction/grille.md" "Grille v3 MARQUEUR-SECRET-GRILLE-V3"
advance 20 "direction: grille v3 MSG-GRILLE-V3" "Carole Petit" >/dev/null
# R1 : dev/ fermé à @dev (bob perd dev/), claire le perd aussi ; carole et alice le gardent.
perms dev 'alice: write' 'carole: read'
R1="$(advance 30 "dev: dossier restreint" "Alice Martin")"
write "$SEED_DIR/dev/choix-tech.md" "ADR v2 MARQUEUR-DEV-V2"
advance 40 "dev: choix tech v2 MSG-DEV-V2" "Alice Martin" >/dev/null
# G2 : bob reçoit rh/ (hors rh/direction/, fermé).
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  bob: read\n# MARQUEUR-RH-PERMS'
G2="$(advance 50 "rh: lecture pour bob" "Carole Petit")"
write "$SEED_DIR/rh/politique-rh.md" "Politique RH v2 MARQUEUR-POLITIQUE-V2"
advance 60 "rh: politique v2" "Carole Petit" >/dev/null
# R2 puis G3 : claire retirée de rh/direction/, grille v4 pendant ce temps, claire réintégrée.
perms rh/direction '"@rh-directors": admin' '# MARQUEUR-DIRECTION-PERMS'
R2="$(advance 70 "direction: claire retirée" "Carole Petit")"
write "$SEED_DIR/rh/direction/grille.md" "Grille v4 MARQUEUR-SECRET-GRILLE-V4"
advance 80 "direction: grille v4 MSG-GRILLE-V4" "Carole Petit" >/dev/null
perms rh/direction '"@rh-directors": admin' 'claire: read' '# MARQUEUR-DIRECTION-PERMS'
G3="$(advance 90 "direction: claire réintégrée" "Carole Petit")"
# G4 : claire reçoit dev/.
perms dev 'alice: write' 'carole: read' 'claire: read'
G4="$(advance 100 "dev: lecture pour claire" "Alice Martin")"
write "$SEED_DIR/company-brain/SKILL.md" "Skill v3 MARQUEUR-SKILL-V3"
H="$(advance 110 "skill: v3" "Etienne Durand")"
G1T=$(tick_of "$G1"); R1T=$(tick_of "$R1"); G2T=$(tick_of "$G2"); R2T=$(tick_of "$R2")
G3T=$(tick_of "$G3"); G4T=$(tick_of "$G4"); HT=$(tick_of "$H")

# Oracle indépendant, écrit à la main d'après les règles ci-dessus (pas d'après la passerelle) :
# may_read <identité> <chemin> <tick> : l'identité pouvait-elle lire ce chemin à ce commit ?
may_read() {
  local u=$1 p=$2 t=$3
  case "$p" in
    rh/direction/*)
      [ "$u" = carole ] && return 0
      [ "$u" = claire ] && { { [ "$t" -ge "$G1T" ] && [ "$t" -lt "$R2T" ]; } || [ "$t" -ge "$G3T" ]; } ;;
    rh/*)
      case $u in alice|carole|claire) return 0 ;; bob) [ "$t" -ge "$G2T" ] ;; *) return 1 ;; esac ;;
    dev/*)
      case $u in alice|carole) return 0 ;; bob) [ "$t" -lt "$R1T" ] ;;
        claire) [ "$t" -lt "$R1T" ] || [ "$t" -ge "$G4T" ] ;; *) return 1 ;; esac ;;
    company-brain/*)
      case $u in alice|bob|carole|claire|agent-brain) return 0 ;; *) return 1 ;; esac ;;
    *) case $u in alice|carole|claire) return 0 ;; *) return 1 ;; esac ;;
  esac
}
# Commit d'origine de chaque tick (les dates de commit sont déterministes et uniques).
ORIG=()
while read -r sha ct; do ORIG[$(( (ct - 1767225600) / 60 ))]="$sha"; done \
  < <(git -C "$SEED_DIR" log --format='%H %ct' main)

# check_view <identité> <clone> : chaque commit de la vue est comparé à son commit d'origine.
#  - noms de fichiers : chaque chemin lisible au commit ET à la tête ;
#  - contenus : chaque fichier identique (même blob) au fichier d'origine ;
#  - messages : identiques, et le commit d'origine change au moins un chemin lisible au commit
#    et à la tête (sinon son message n'avait pas à apparaître).
check_view() {
  local u=$1 d=$2 n=0 bad=0 c t o mode type blob path seen
  for c in $(git -C "$d" rev-list HEAD); do
    n=$((n + 1))
    t=$(( ($(git -C "$d" log -1 --format=%ct "$c") - 1767225600) / 60 )); o="${ORIG[$t]:-}"
    if [ -z "$o" ]; then echo "      $u $c : commit d'origine introuvable"; bad=$((bad + 1)); continue; fi
    while IFS=$' \t' read -r mode type blob path; do
      if ! may_read "$u" "$path" "$t" || ! may_read "$u" "$path" "$HT"; then
        echo "      $u tick $t : chemin illisible montré : $path"; bad=$((bad + 1))
      elif [ "$blob" != "$(git -C "$SEED_DIR" rev-parse "$o:$path")" ]; then
        echo "      $u tick $t : contenu différent de l'origine : $path"; bad=$((bad + 1))
      fi
    done < <(git -C "$d" ls-tree -r "$c")
    [ "$(git -C "$d" log -1 --format=%B "$c")" = "$(git -C "$SEED_DIR" log -1 --format=%B "$o")" ] ||
      { echo "      $u tick $t : message différent"; bad=$((bad + 1)); }
    seen=0
    while read -r path; do
      may_read "$u" "$path" "$t" && may_read "$u" "$path" "$HT" && { seen=1; break; }
    done < <(git -C "$SEED_DIR" diff-tree --root --no-commit-id -r --name-only "$o")
    [ "$seen" = 1 ] || { echo "      $u tick $t : message d'un commit sans chemin lisible : $(git -C "$d" log -1 --format=%s "$c")"; bad=$((bad + 1)); }
  done
  echo "$u $n $bad" >>"$WORK/inv"
}

: >"$WORK/inv"
for u in alice bob carole claire agent-brain; do
  run git clone -q "$(gw_url "$u")" "$WORK/fin-$u"; must "$u : clone à la tête" 0 "$RC"
  check_view "$u" "$WORK/fin-$u"
done
while read -r u n bad; do
  must "invariant commit par commit pour $u ($n commits : noms, contenus, messages)" 0 "$bad"
done <"$WORK/inv"
say "filtre de claire à la tête (deux bornes : G3=${G3:0:12}, G4=${G4:0:12}) : $(last_filter claire)"
say "filtre de bob à la tête (une borne : G2=${G2:0:12}) : $(last_filter bob)"

# Contrôles directs, lisibles sans l'oracle.
must "claire : grilles v1, v2, v3 et leurs messages absents ; v4 présente (à partir de G3)" \
  "MARQUEUR-SECRET-GRILLE-V4 " \
  "$(list_markers "$WORK/fin-claire" 'MARQUEUR-SECRET-GRILLE-V[0-9]|MSG-CACHE-GRILLE-V2|MSG-GRILLE-V[0-9]')"
must "claire : ADR v1 et message de l'ADR v2 absents ; ADR v2 présent (à partir de G4)" \
  "MARQUEUR-DEV-V2 " "$(list_markers "$WORK/fin-claire" 'MARQUEUR-DEV-V[0-9]|MSG-DEV-V2')"
must "bob : dev/ absent de tout l'historique (restreint à la tête)" "" \
  "$(list_markers "$WORK/fin-bob" 'MARQUEUR-DEV-V[0-9]|MSG-DEV-V2|choix tech')"
must "bob : rh/ visible depuis G2 (politique v1 telle qu'à G2, puis v2)" \
  "MARQUEUR-POLITIQUE-V1 MARQUEUR-POLITIQUE-V2 " "$(list_markers "$WORK/fin-bob" 'MARQUEUR-POLITIQUE-V[0-9]')"
for u in alice carole agent-brain; do
  head_of "$u" >/dev/null
  must "$u (aucun changement de droits) : filtre simple, sans période" "non" \
    "$(last_filter "$u" | grep -q ':rev(' && echo oui || echo non)"
done

# Vues stables : un fetch ordinaire des clones faits avant tous les changements.
for u in alice bob carole claire; do
  old="$(git -C "$WORK/avant-$u" rev-parse HEAD)"
  run git -C "$WORK/avant-$u" fetch origin
  anc="$(git -C "$WORK/avant-$u" merge-base --is-ancestor "$old" origin/main && echo oui || echo non)"
  case $u in
    alice|carole) must "vues stables : fetch de $u à la fin, avance rapide" "oui" "$anc" ;;
    *) say "fetch de $u à la fin (droits changés depuis le clone) : avance rapide = $anc" ;;
  esac
done

# --- Durées (millisecondes, indicatives) : bob (une période), claire (trois périodes),
# alice (aucune période). Premier appel après démarrage = calcul complet de l'historique.
gateway_restart; wait_gateway
for u in alice bob claire; do
  cold=$(timed git ls-remote "$(gw_url "$u")")
  w=(); for _ in 1 2 3 4 5; do w+=("$(timed git ls-remote "$(gw_url "$u")")"); done
  c=(); for i in 1 2 3; do rm -rf "$WORK/t-$u"; c+=("$(timed git clone -q "$(gw_url "$u")" "$WORK/t-$u")"); done
  say "durées $u : ls-remote premier ${cold} ms, ensuite médiane $(mediane "${w[@]}") ms ; clone médiane $(mediane "${c[@]}") ms (${c[*]})"
done
finish
