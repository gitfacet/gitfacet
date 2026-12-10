#!/usr/bin/env bash
# Banc hermétique multi-locataire (lot B, #15) : isolation entre deux organisations dans l'image
# SaaS. Tout tourne dans Docker, sans Internet :
#
#   client git (poste) → passerelle gitfacet-saas (image construite avec identity-dev)
#                          ├─ faux plan de contrôle web (interface I4, état modifié en cours de test)
#                          └─ josh-proxy par espace de travail → amont local à deux dépôts
#
# Amont : gitfacet/e2e-tenant-a et gitfacet/e2e-tenant-b, chacun protégé par son propre jeton
# (le jeton de A ne lit pas B). Personnes : alice (organisation A) et bob (organisation B), qui
# se présentent à la passerelle en identity-dev sous leur identifiant Clerk factice
# (user_alice, user_bob : la passerelle SaaS n'accepte que des sujets `user_…`).
#
# Scénarios M01 à M12 de docs/design/opus-work-packages.md §4.3.
#
# Usage : tests/e2e/run-multitenant-e2e.sh
#   MULTITENANT_IMAGE=…   image déjà construite (sinon construite avec --build-arg
#                         CARGO_FEATURES=identity-dev depuis dist/Dockerfile.saas)
#   KEEP=1                garde les conteneurs à la fin
# Sortie : code 0 si les douze scénarios réussissent. Journal de la passerelle :
# tests/e2e/.work/multitenant/gateway.log (contrôle B-10 : aucun jeton).
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
MT_DIR="$HERE/multitenant"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
PHASE0_DIR="$HERE/../phase0"
PROJECT="${MT_PROJECT:-gitfacet-mt}"
WORK="${MT_WORK:-$HERE/.work/multitenant}"
GW="${PROJECT}-gateway"
IMAGE="${MULTITENANT_IMAGE:-}"
export MT_PROJECT="$PROJECT" MT_WORK="$WORK"

for bin in docker git curl python3; do
  command -v "$bin" >/dev/null 2>&1 || { echo "multitenant : $bin introuvable" >&2; exit 1; }
done

rm -rf "$WORK"
mkdir -p "$WORK/auth" "$WORK/state" "$WORK/client"
WORK="$(cd "$WORK" && pwd)"
export MT_WORK="$WORK"
chmod 0777 "$WORK/state"

# Valeurs factices tirées au hasard à chaque exécution : secret partagé gateway ↔ web et
# jetons d'installation (préfixe ghs_ des vrais jetons, pour que le contrôle B-10 ait un sens).
rand() { python3 -c 'import secrets; print(secrets.token_hex(12))'; }
MT_INTERNAL_SECRET="e2e-$(rand)$(rand)"
export MT_INTERNAL_SECRET
TOKEN_A1="ghs_e2eA1$(rand)"
TOKEN_A2="ghs_e2eA2$(rand)"
TOKEN_B1="ghs_e2eB1$(rand)"
export TOKEN_A1 TOKEN_A2 TOKEN_B1
WS_A="0a0a0a0a-0000-4000-8000-00000000000a"
WS_B="0b0b0b0b-0000-4000-8000-00000000000b"
REPO_A="gitfacet/e2e-tenant-a"
REPO_B="gitfacet/e2e-tenant-b"

# Client git isolé : aucune configuration du poste.
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL="$WORK/gitconfig"
export GIT_CEILING_DIRECTORIES="$WORK"
export GIT_TERMINAL_PROMPT=0
cat >"$GIT_CONFIG_GLOBAL" <<'EOF'
[init]
	defaultBranch = main
[advice]
	detachedHead = false
[core]
	hooksPath = /dev/null
[user]
	name = Banc multi-locataire
	email = e2e@example.test
EOF

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose -p "$PROJECT" \
    --env-file "$PHASE0_DIR/versions.env" --env-file "$HERE/versions.env" \
    -f "$MT_DIR/compose.yaml" "$@"
}

# ---------------------------------------------------------------------------- résultats
PASSED=""
FAILED=""
pass() { echo "  OK    $1 : $2"; PASSED="$PASSED $1"; }
fail() { echo "  ÉCHEC $1 : $2" >&2; FAILED="$FAILED $1"; }
die() { echo "multitenant : $*" >&2; exit 1; }

save_gateway_log() {
  if docker inspect "$GW" >/dev/null 2>&1; then
    {
      echo "===== passerelle ($(docker inspect -f '{{.Config.Image}}' "$GW")) ====="
      docker logs "$GW" 2>&1
    } >>"$WORK/gateway.log"
  fi
}

# shellcheck disable=SC2329 # appelée par trap
cleanup() {
  save_gateway_log
  compose exec -T upstream cat /srv/www/access.log >"$WORK/upstream-access.log" 2>/dev/null || true
  if [ -z "${KEEP:-}" ]; then
    docker rm -f -v "$GW" >/dev/null 2>&1
    compose down -v -t 3 >/dev/null 2>&1
  fi
  [ -n "${SAMPLER_PID:-}" ] && kill "$SAMPLER_PID" 2>/dev/null
  [ -n "${LOOP_PID:-}" ] && kill "$LOOP_PID" 2>/dev/null
  return 0
}
trap cleanup EXIT

# Restes d'une exécution précédente (KEEP=1) : leurs montages visent un dossier supprimé.
docker rm -f -v "$GW" >/dev/null 2>&1
compose down -v -t 1 >/dev/null 2>&1

# ---------------------------------------------------------------------------- image
if [ -z "$IMAGE" ]; then
  IMAGE=gitfacet-saas:e2e
  echo "Construction de $IMAGE (identity-dev)…"
  docker build -q -f "$REPO_ROOT/dist/Dockerfile.saas" --build-arg CARGO_FEATURES=identity-dev \
    -t "$IMAGE" "$REPO_ROOT" >"$WORK/build.log" 2>&1 \
    || { tail -30 "$WORK/build.log" >&2; die "construction de l'image"; }
fi

# ---------------------------------------------------------------------------- état du plan de contrôle
write_auth() { # write_auth <a|b|none> <jeton|vide>
  if [ -n "$2" ]; then
    printf 'x-access-token:%s\n' "$2" >"$WORK/auth/users-$1.tmp"
  else
    : >"$WORK/auth/users-$1.tmp"
  fi
  chmod 0644 "$WORK/auth/users-$1.tmp"
  mv "$WORK/auth/users-$1.tmp" "$WORK/auth/users-$1"
}
write_auth a "$TOKEN_A1"
write_auth b "$TOKEN_B1"
write_auth none ""

# state_py '<code python modifiant le dictionnaire s>'
state_py() {
  python3 -I - "$WORK/state/state.json" "$1" <<'PY'
import json, os, sys
path, code = sys.argv[1], sys.argv[2]
try:
    s = json.load(open(path))
except FileNotFoundError:
    s = {}
exec(code, {"s": s, "os": os})
tmp = path + ".tmp"
json.dump(s, open(tmp, "w"), indent=1)
os.chmod(tmp, 0o666)
os.replace(tmp, path)
PY
}
state_py "
s['health'] = True
s['members'] = {'user_alice': ['org-a'], 'user_bob': ['org-b']}
s['repos'] = {
  '$REPO_A': {'org': 'org-a', 'workspace_id': '$WS_A', 'slug': 'e2e-a', 'branch': 'main', 'token': os.environ['TOKEN_A1']},
  '$REPO_B': {'org': 'org-b', 'workspace_id': '$WS_B', 'slug': 'e2e-b', 'branch': 'main', 'token': os.environ['TOKEN_B1']},
}"
: >"$WORK/state/calls.log"
chmod 0666 "$WORK/state/calls.log"
calls_count() { wc -l <"$WORK/state/calls.log" | tr -d ' '; }

# ---------------------------------------------------------------------------- amont et jeu de données
echo "Démarrage de l'amont et du faux plan de contrôle ($PROJECT)…"
compose up -d --build --quiet-pull upstream control >"$WORK/compose-up.log" 2>&1 \
  || { cat "$WORK/compose-up.log" >&2; die "démarrage de l'amont"; }

up_exec() { compose exec -T -u lighttpd upstream "$@"; }
compose exec -T upstream sh -c 'mkdir -p /srv/gitfacet && chown lighttpd:lighttpd /srv/gitfacet' \
  || die "préparation de l'amont"

seed() { # seed <dossier> <nom du dépôt> <personne> <marqueur>
  local d="$1" name="$2" who="$3" mark="$4"
  rm -rf "$d"
  git init -q "$d"
  mkdir -p "$d/.org" "$d/docs" "$d/prive"
  # Administrateur distinct et dossier caché : la vue de la personne est filtrée, donc josh
  # écrit des objets à chaque clone et à chaque push (nécessaire au seuil de paquets de M09).
  printf 'version: 2\nusers:\n  user_root:\n    admin: true\n    email: root@example.test\n  %s:\n    email: %s@example.test\n' "$who" "$who" >"$d/.org/users.yaml"
  printf 'version: 2\ngrants:\n  %s: write\n' "$who" >"$d/.permissions"
  printf 'version: 2\ninherit: false\ngrants:\n  user_root: admin\n' >"$d/prive/.permissions"
  printf 'Caché %s\n' "$mark" >"$d/prive/cache.md"
  printf 'Dépôt %s %s\n' "$name" "$mark" >"$d/README.md"
  printf 'Notes %s\n' "$mark" >"$d/docs/notes.md"
  git -C "$d" add -A
  GIT_AUTHOR_DATE='2026-01-01T09:00:00Z' GIT_COMMITTER_DATE='2026-01-01T09:00:00Z' \
    git -C "$d" commit -q -m "init: $name"
  git -C "$d" bundle create "$d.bundle" main >/dev/null 2>&1
  compose exec -T upstream new-repo gitfacet "$name" >/dev/null || return 1
  up_exec sh -c "cat >/tmp/seed.bundle && git -C /srv/gitfacet/$name.git fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" \
    <"$d.bundle"
}
seed "$WORK/seed-a" e2e-tenant-a user_alice MARQUEUR-TENANT-A || die "jeu de données A"
seed "$WORK/seed-b" e2e-tenant-b user_bob MARQUEUR-TENANT-B || die "jeu de données B"
up_head() { up_exec git -C "/srv/gitfacet/$1.git" rev-parse refs/heads/main 2>/dev/null | tr -d '\r'; }

# L'amont refuse bien chaque dépôt avec le jeton de l'autre.
amont_code() { # amont_code <dépôt> <jeton>
  compose exec -T upstream sh -c "wget -q -S -O /dev/null --header='Authorization: Basic $(printf 'x-access-token:%s' "$2" | base64 | tr -d '\n')' 'http://127.0.0.1/gitfacet/$1.git/info/refs?service=git-upload-pack' 2>&1 | sed -n 's/^ *HTTP\/[0-9.]* \([0-9]*\).*/\1/p' | tail -1"
}
[ "$(amont_code e2e-tenant-a "$TOKEN_A1")" = 200 ] || die "l'amont refuse A avec le jeton de A"
[ "$(amont_code e2e-tenant-b "$TOKEN_A1")" = 401 ] || die "l'amont accepte B avec le jeton de A"
[ "$(amont_code e2e-tenant-a "$TOKEN_B1")" = 401 ] || die "l'amont accepte A avec le jeton de B"
# Le journal d'accès ne garde que les requêtes de josh à partir d'ici.
compose exec -T upstream sh -c ': >/srv/www/access.log'

# ---------------------------------------------------------------------------- passerelle
GW_PORT=""
start_gateway() { # start_gateway <phase> [VAR=valeur…]
  local phase="$1" envs=() kv i
  shift
  for kv in "$@"; do envs+=(-e "$kv"); done
  save_gateway_log
  docker rm -f -v "$GW" >/dev/null 2>&1
  docker run -d --name "$GW" \
    --network "${PROJECT}_default" \
    -p 127.0.0.1::8080 \
    --cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID \
    --security-opt=no-new-privileges:true \
    --pids-limit 512 --memory 2g \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITFACET_CONTROL_URL=http://control:8080 -e GITFACET_CONTROL_ALLOW_HTTP=1 \
    -e INTERNAL_API_SECRET="$MT_INTERNAL_SECRET" \
    -e JOSH_REMOTE=http://upstream:80 \
    -e JOSH_POOL_DISK_HIGH_PCT=100 -e JOSH_POOL_DISK_LOW_PCT=99 -e JOSH_POOL_DISK_CRITICAL_PCT=100 \
    -e RUST_LOG=info,gitacl_gateway=debug -e NO_COLOR=1 \
    "${envs[@]}" \
    "$IMAGE" >/dev/null || die "démarrage de la passerelle ($phase)"
  GW_PORT="$(docker port "$GW" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
  for i in $(seq 1 120); do
    if [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GW_PORT/ready")" = 200 ]; then
      echo "Passerelle prête ($phase, port $GW_PORT)."
      return 0
    fi
    sleep 0.5
  done
  docker logs "$GW" 2>&1 | tail -30 >&2
  die "passerelle pas prête ($phase)"
}

josh_count() {
  docker exec -u 2001:2001 "$GW" sh -c 'n=0; for f in /proc/[0-9]*/comm; do [ "$(cat "$f" 2>/dev/null)" = josh-proxy ] && n=$((n+1)); done; echo $n' \
    | tr -d '\r'
}
# Processus zombies du conteneur (orphelins non ramassés : tini doit les ramasser).
zombies() {
  docker exec "$GW" sh -c 'n=0; for f in /proc/[0-9]*/stat; do s="$(cut -d" " -f3 "$f" 2>/dev/null)"; [ "$s" = Z ] && n=$((n+1)); done; echo $n' \
    | tr -d '\r'
}
# « nom uid » de chaque processus du conteneur (preuve de l'abandon des droits root).
proc_uids() {
  docker exec -u 2001:2001 "$GW" sh -c 'for d in /proc/[0-9]*; do printf "%s %s\n" "$(cat "$d/comm" 2>/dev/null)" "$(awk "/^Uid:/ {print \$2}" "$d/status" 2>/dev/null)"; done' \
    | tr -d '\r'
}
packs() { # packs <espace de travail> : liste des paquets du dépôt interne de josh
  docker exec -u 2001:2001 "$GW" sh -c "ls /cache/josh/$1/overlay/objects/pack 2>/dev/null | grep '\\.pack\$' || true" | tr -d '\r'
}
url() { # url <personne> <dépôt>
  printf 'http://%s:dev@127.0.0.1:%s/%s.git' "$1" "$GW_PORT" "$2"
}
now_ms() { python3 -c 'import time; print(int(time.time() * 1000))'; }

RC=0
OUT=""
g() { OUT="$(git "$@" 2>&1)"; RC=$?; }
clone() { # clone <personne> <dépôt> <dossier>
  rm -rf "$3"
  g clone -q "$(url "$1" "$2")" "$3"
}

# probe <fichier de sortie> <personne|-> <chemin> : code HTTP ; en-têtes (sans Date) et corps
# dans <fichier>.head et <fichier>.body.
probe() {
  local out="$1" who="$2" path="$3" code auth=()
  [ "$who" != - ] && auth=(-u "$who:dev")
  code="$(curl -sS --path-as-is ${auth[@]+"${auth[@]}"} -D "$out.rawhead" -o "$out.body" -w '%{http_code}' \
    "http://127.0.0.1:$GW_PORT$path")"
  tr -d '\r' <"$out.rawhead" | grep -vi '^date:' >"$out.head"
  echo "$code"
}

# ============================================================================ phase 1
echo
echo "Phase 1 : JOSH_POOL_MAX_WORKERS=1, JOSH_POOL_IDLE_SECS=3, GITFACET_MEMBERSHIP_TTL_SECS=2"
start_gateway phase1 JOSH_POOL_MAX_WORKERS=1 JOSH_POOL_IDLE_SECS=3 GITFACET_MEMBERSHIP_TTL_SECS=2
P="$WORK/client"
proc_uids >"$WORK/proc-uids.txt"
echo "Processus de la passerelle (nom uid) : $(grep -E '^(tini|gitfacet-saas) ' "$WORK/proc-uids.txt" | tr '\n' ' ')"
grep -qx 'gitfacet-saas 2001' "$WORK/proc-uids.txt" || die "gitfacet-saas ne tourne pas en UID 2001"
grep -qx 'tini 2001' "$WORK/proc-uids.txt" || die "tini ne tourne pas en UID 2001"
[ "$(docker exec -u 2001:2001 "$GW" cat /proc/1/comm | tr -d '\r')" = tini ] || die "tini n'est pas le processus n° 1"
if grep -q ' 0$' "$WORK/proc-uids.txt"; then die "processus root dans la passerelle : $(grep ' 0$' "$WORK/proc-uids.txt" | tr '\n' ' ')"; fi

# M03 — sans identifiants : 401 identiques, aucun appel au plan de contrôle.
before="$(calls_count)"
c1="$(probe "$P/m03-a" - "/$REPO_A.git/info/refs?service=git-upload-pack")"
c2="$(probe "$P/m03-x" - "/gitfacet/nexiste-pas.git/info/refs?service=git-upload-pack")"
if [ "$c1" = 401 ] && [ "$c2" = 401 ] && cmp -s "$P/m03-a.head" "$P/m03-x.head" \
  && cmp -s "$P/m03-a.body" "$P/m03-x.body" && [ "$(calls_count)" = "$before" ]; then
  pass M03 "401 identiques sans identifiants, aucun appel au plan de contrôle"
else
  fail M03 "codes $c1/$c2, appels $before → $(calls_count)"
fi

# M04 — chemins piégés : 404, aucun appel, aucun josh démarré.
before="$(calls_count)"
m04_ok=1
for path in \
  "/$REPO_A.git@HEAD:/docs.git/info/refs?service=git-upload-pack" \
  "/$REPO_A.git:/docs.git/info/refs?service=git-upload-pack" \
  "/~/graphql/$REPO_A.git" \
  "/gitfacet/~/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/gitfacet/%2e%2e/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/gitfacet/../gitfacet/e2e-tenant-a.git/info/refs?service=git-upload-pack" \
  "/x/$REPO_A.git/info/refs?service=git-upload-pack" \
  "/x/y/$REPO_A.git/info/refs?service=git-upload-pack"; do
  code="$(probe "$P/m04" user_alice "$path")"
  if [ "$code" != 404 ]; then
    m04_ok=0
    echo "    $path → $code" >&2
  fi
done
cache_entries="$(docker exec -u 2001:2001 "$GW" sh -c 'ls -A /cache/josh | wc -l' | tr -d ' \r')"
if [ "$m04_ok" = 1 ] && [ "$(calls_count)" = "$before" ] && [ "$(josh_count)" = 0 ] \
  && [ "$cache_entries" = 0 ]; then
  pass M04 "8 chemins piégés → 404, aucun appel, aucun josh"
else
  fail M04 "appels $before → $(calls_count), josh $(josh_count), cache $cache_entries"
fi

# M01 — alice clone A, bob clone B.
clone user_alice "$REPO_A" "$P/m01-a"; rc_a=$RC; out_a="$OUT"
clone user_bob "$REPO_B" "$P/m01-b"; rc_b=$RC; out_b="$OUT"
if [ "$rc_a" = 0 ] && [ "$rc_b" = 0 ] \
  && grep -q MARQUEUR-TENANT-A "$P/m01-a/README.md" && grep -q MARQUEUR-TENANT-B "$P/m01-b/README.md" \
  && ! grep -rq MARQUEUR-TENANT-B "$P/m01-a" && ! grep -rq MARQUEUR-TENANT-A "$P/m01-b"; then
  pass M01 "alice → A et bob → B, contenus corrects"
else
  fail M01 "codes $rc_a/$rc_b : $out_a $out_b"
fi

# M06 — l'amont n'a vu chaque dépôt qu'avec ses propres identifiants.
# lighttpd écrit son journal d'accès par paquets : attente des lectures des deux dépôts.
for _ in $(seq 1 40); do
  compose exec -T upstream cat /srv/www/access.log >"$WORK/upstream-m06.log"
  grep -v '^127\.0\.0\.1 ' "$WORK/upstream-m06.log" | grep -q 'e2e-tenant-a\.git.*" 200 ' \
    && grep -v '^127\.0\.0\.1 ' "$WORK/upstream-m06.log" | grep -q 'e2e-tenant-b\.git.*" 200 ' \
    && break
  sleep 0.5
done
if python3 -I - "$WORK/upstream-m06.log" <<'PY'
import base64, os, re, sys
tokens = {"e2e-tenant-a": {os.environ["TOKEN_A1"], os.environ["TOKEN_A2"]},
          "e2e-tenant-b": {os.environ["TOKEN_B1"]}}
others = {"e2e-tenant-a": {os.environ["TOKEN_B1"]},
          "e2e-tenant-b": {os.environ["TOKEN_A1"], os.environ["TOKEN_A2"]}}
line_re = re.compile(r'"(?:GET|POST) /gitfacet/(e2e-tenant-[ab])\.git[^"]*" (\d+) auth=(.*)$')
ok = {"e2e-tenant-a": 0, "e2e-tenant-b": 0}
bad = []
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    # 127.0.0.1 : contrôles du banc lui-même avant la passerelle (lighttpd écrit son journal
    # par paquets, la remise à zéro ne les efface pas toujours).
    if line.startswith("127.0.0.1 "):
        continue
    m = line_re.search(line.strip())
    if not m:
        continue
    repo, status, auth = m.group(1), int(m.group(2)), m.group(3).strip()
    password = ""
    if auth.startswith("Basic "):
        try:
            password = base64.b64decode(auth[6:]).decode().split(":", 1)[1]
        except Exception:
            password = "?"
    if password in others[repo]:
        bad.append("%s lu avec le jeton de l'autre dépôt (%d)" % (repo, status))
    if 200 <= status < 300:
        if password not in tokens[repo]:
            bad.append("%s servi (%d) sans son propre jeton" % (repo, status))
        ok[repo] += 1
for repo, n in ok.items():
    if n == 0:
        bad.append("%s jamais lu" % repo)
for b in bad:
    print("    " + b, file=sys.stderr)
print("    lectures réussies : A=%d, B=%d" % (ok["e2e-tenant-a"], ok["e2e-tenant-b"]))
sys.exit(1 if bad else 0)
PY
then
  pass M06 "journal de l'amont : chaque dépôt lu avec ses seuls identifiants"
else
  fail M06 "identifiants croisés dans le journal de l'amont"
fi

# M02 — alice demande B puis un dépôt inexistant : 404 identiques.
c1="$(probe "$P/m02-b" user_alice "/$REPO_B.git/info/refs?service=git-upload-pack")"
c2="$(probe "$P/m02-x" user_alice "/gitfacet/nexiste-pas.git/info/refs?service=git-upload-pack")"
g ls-remote "$(url user_alice "$REPO_B")"; rc_git=$RC
if [ "$c1" = 404 ] && [ "$c2" = 404 ] && cmp -s "$P/m02-b.head" "$P/m02-x.head" \
  && cmp -s "$P/m02-b.body" "$P/m02-x.body" && [ "$rc_git" != 0 ]; then
  pass M02 "404 identiques (code, en-têtes, corps) pour B et pour un dépôt inexistant"
else
  fail M02 "codes $c1/$c2"
  diff "$P/m02-b.head" "$P/m02-x.head" >&2
fi

# M05 — bob demande sur B la tête de A : refusé, aucun objet de A servi.
head_a_up="$(up_head e2e-tenant-a)"
head_a_seen="$(git -C "$P/m01-a" rev-parse HEAD)"
m05_ok=1
for sha in "$head_a_up" "$head_a_seen"; do
  g -C "$P/m01-b" fetch -q origin "$sha"
  if [ "$RC" = 0 ] || git -C "$P/m01-b" cat-file -e "$sha" 2>/dev/null; then
    m05_ok=0
    echo "    $sha servi à bob" >&2
  fi
done
if [ "$m05_ok" = 1 ] && ! git -C "$P/m01-b" log --all -p 2>/dev/null | grep -q MARQUEUR-TENANT-A; then
  pass M05 "tête de A refusée sur B, aucun objet de A chez bob"
else
  fail M05 "objet de A servi sur B"
fi

# M07 — inactivité : zéro josh après 6 s, dossier conservé, nouveau clone réussi.
sleep 6
n_josh="$(josh_count)"
n_zombies="$(zombies)"
if docker exec -u 2001:2001 "$GW" test -d "/cache/josh/$WS_A"; then dir_a=1; else dir_a=0; fi
clone user_alice "$REPO_A" "$P/m07-a"
if [ "$n_josh" = 0 ] && [ "$n_zombies" = 0 ] && [ "$dir_a" = 1 ] && [ "$RC" = 0 ] && grep -q MARQUEUR-TENANT-A "$P/m07-a/README.md"; then
  pass M07 "0 josh et 0 zombie après inactivité, dossier de A conservé, clone suivant réussi"
else
  fail M07 "josh $n_josh, zombies $n_zombies, dossier $dir_a, clone $RC : $OUT"
fi

# M08 — un seul emplacement : A, B, A ; jamais plus d'un josh.
: >"$WORK/m08-samples"
touch "$WORK/m08-run"
(
  while [ -e "$WORK/m08-run" ]; do
    josh_count >>"$WORK/m08-samples"
    sleep 0.2
  done
) &
SAMPLER_PID=$!
clone user_alice "$REPO_A" "$P/m08-a1"; r1=$RC
clone user_bob "$REPO_B" "$P/m08-b"; r2=$RC
clone user_alice "$REPO_A" "$P/m08-a2"; r3=$RC
rm -f "$WORK/m08-run"
wait "$SAMPLER_PID" 2>/dev/null
SAMPLER_PID=""
max_josh="$(sort -n "$WORK/m08-samples" | tail -1)"
if [ "$r1$r2$r3" = 000 ] && [ "${max_josh:-9}" -le 1 ]; then
  pass M08 "A, B, A réussis ; au plus $max_josh josh à la fois ($(wc -l <"$WORK/m08-samples" | tr -d ' ') mesures)"
else
  fail M08 "codes $r1/$r2/$r3, maximum $max_josh josh"
fi

# M10 — alice retirée de l'organisation A : 404 en 3 s au plus.
c="$(probe "$P/m10" user_alice "/$REPO_A.git/info/refs?service=git-upload-pack")"
[ "$c" = 200 ] || echo "    avant retrait : $c" >&2
state_py "s['members']['user_alice'] = []"
t0="$(now_ms)"
elapsed=""
while :; do
  c="$(probe "$P/m10" user_alice "/$REPO_A.git/info/refs?service=git-upload-pack")"
  t="$(now_ms)"
  if [ "$c" = 404 ]; then elapsed=$((t - t0)); break; fi
  [ $((t - t0)) -gt 6000 ] && break
  sleep 0.2
done
state_py "s['members']['user_alice'] = ['org-a']"
if [ -n "$elapsed" ] && [ "$elapsed" -le 3000 ]; then
  pass M10 "404 pour alice ${elapsed} ms après son retrait"
else
  fail M10 "toujours servie après 6 s (dernier code $c)"
fi
sleep 3 # fin de l'entrée négative (durée de vie 2 s)

# M11 — identifiants amont de A changés : 502, puis "refresh": true, puis succès.
clone user_alice "$REPO_A" "$P/m11-warm" # jeton A1 en cache dans la passerelle
write_auth a "$TOKEN_A2"
state_py "s['repos']['$REPO_A']['token'] = os.environ['TOKEN_A2']; s['repos']['$REPO_A']['cached_token'] = os.environ['TOKEN_A1']"
before="$(calls_count)"
g ls-remote "$(url user_alice "$REPO_A")"; rc1=$RC; out1="$OUT"
clone user_alice "$REPO_A" "$P/m11-a"; rc2=$RC; out2="$OUT"
refreshed="$(tail -n +"$((before + 1))" "$WORK/state/calls.log" \
  | python3 -I -c 'import json,sys; print(sum(1 for l in sys.stdin if json.loads(l).get("refresh") is True and json.loads(l).get("repo") == sys.argv[1]))' "$REPO_A")"
if [ "$rc1" != 0 ] && printf '%s' "$out1" | grep -q 502 && [ "${refreshed:-0}" -ge 1 ] && [ "$rc2" = 0 ]; then
  pass M11 "502 avec l'ancien jeton, puis demande refresh=true, puis clone réussi"
else
  fail M11 "1re opération $rc1 ($out1), refresh=$refreshed, 2e opération $rc2 ($out2)"
fi

# ============================================================================ phase 2
echo
echo "Phase 2 : JOSH_POOL_MAX_WORKERS=2, GITACL_REPACK_SOFT_PACKS=6"
start_gateway phase2 JOSH_POOL_MAX_WORKERS=2 GITACL_REPACK_SOFT_PACKS=6 GITFACET_MEMBERSHIP_TTL_SECS=2

# M09 — A remplie jusqu'au seuil pendant que bob clone B en boucle.
clone user_alice "$REPO_A" "$P/m09-a"; r_a=$RC
clone user_bob "$REPO_B" "$P/m09-b0"; r_b=$RC
[ "$r_a$r_b" = 00 ] || fail M09 "clones initiaux $r_a/$r_b : $OUT"
packs "$WS_B" >"$WORK/m09-b-before"
: >"$WORK/m09-bob"
touch "$WORK/m09-run"
(
  i=0
  while [ -e "$WORK/m09-run" ]; do
    i=$((i + 1))
    t0="$(now_ms)"
    if git clone -q "$(url user_bob "$REPO_B")" "$P/m09-b-$i" >/dev/null 2>&1; then rc=0; else rc=$?; fi
    echo "$rc $(($(now_ms) - t0))" >>"$WORK/m09-bob"
    rm -rf "$P/m09-b-$i"
  done
) &
LOOP_PID=$!
max_a=0
push_fail=0
repacked=0
for i in $(seq 1 14); do
  printf 'Écriture %s\n' "$i" >"$P/m09-a/docs/ecriture-$i.md"
  git -C "$P/m09-a" add -A
  git -C "$P/m09-a" commit -q -m "écriture $i"
  if ! git -C "$P/m09-a" push -q origin HEAD:main >"$WORK/m09-push.log" 2>&1; then
    push_fail=$((push_fail + 1))
    cat "$WORK/m09-push.log" >&2
    g -C "$P/m09-a" pull -q --rebase origin main
  fi
  n="$(packs "$WS_A" | wc -l | tr -d ' ')"
  [ "$n" -gt "$max_a" ] && max_a=$n
  if docker logs "$GW" 2>&1 | grep 'regroupement des paquets de josh' | grep -q "$WS_A"; then
    repacked=$((repacked + 1))
    [ "$repacked" -ge 2 ] && break
  fi
done
sleep 2
rm -f "$WORK/m09-run"
wait "$LOOP_PID" 2>/dev/null
LOOP_PID=""
final_a="$(packs "$WS_A" | wc -l | tr -d ' ')"
packs "$WS_B" >"$WORK/m09-b-after"
log_a="$(docker logs "$GW" 2>&1 | grep 'regroupement des paquets de josh' | grep -c "$WS_A")"
log_b="$(docker logs "$GW" 2>&1 | grep 'regroupement des paquets de josh' | grep -c "$WS_B")"
# Premier regroupement de A d'après le journal : paquets avant et après (le banc ne voit pas
# toujours le pic, le regroupement part dès la fin de l'écriture qui atteint le seuil).
first_a="$(docker logs "$GW" 2>&1 | grep 'regroupement des paquets de josh' | grep "$WS_A" | head -1)"
before_a="$(printf '%s' "$first_a" | sed -nE 's/.*packs_before=([0-9]+).*/\1/p')"
after_a="$(printf '%s' "$first_a" | sed -nE 's/.*packs_after=([0-9]+).*/\1/p')"
bob_runs="$(wc -l <"$WORK/m09-bob" | tr -d ' ')"
bob_fail="$(awk '$1 != 0' "$WORK/m09-bob" | wc -l | tr -d ' ')"
bob_max="$(awk '{ if ($2 > m) m = $2 } END { print m + 0 }' "$WORK/m09-bob")"
b_touched="$(comm -23 "$WORK/m09-b-before" "$WORK/m09-b-after" | wc -l | tr -d ' ')"
echo "    A : max observé $max_a paquets, final $final_a, $log_a regroupement(s) (1er : ${before_a:-?} → ${after_a:-?}) ; B : $bob_runs clones, $bob_fail échec(s), max ${bob_max} ms, $log_b regroupement(s)"
if [ "$push_fail" = 0 ] && [ "$log_a" -ge 1 ] && [ "$log_b" = 0 ] && [ "${before_a:-0}" -ge 6 ] \
  && [ "${after_a:-99}" -lt "${before_a:-0}" ] && [ "$final_a" -lt 6 ] && [ "$bob_runs" -ge 1 ] && [ "$bob_fail" = 0 ] \
  && [ "$bob_max" -lt 20000 ] && [ "$b_touched" = 0 ]; then
  pass M09 "regroupement de A seulement ($before_a → $after_a paquets), B jamais en échec ni bloqué, paquets de B intacts"
else
  fail M09 "pushs en échec $push_fail, journal A=$log_a B=$log_b, paquets A ${before_a:-?} → ${after_a:-?} (final $final_a), bob $bob_fail/$bob_runs (max ${bob_max} ms), paquets de B retirés $b_touched"
fi

# M12 — plan de contrôle arrêté : /ready 503, dépôt non encore en cache 503 (ni 401 ni 404).
compose stop -t 2 control >/dev/null 2>&1
r="$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GW_PORT/ready")"
c="$(probe "$P/m12" user_alice "/gitfacet/jamais-vu.git/info/refs?service=git-upload-pack")"
c_anon="$(probe "$P/m12-anon" - "/gitfacet/jamais-vu.git/info/refs?service=git-upload-pack")"
if [ "$r" = 503 ] && [ "$c" = 503 ] && [ "$c_anon" = 401 ]; then
  pass M12 "/ready 503 et dépôt inconnu du cache 503 quand le plan de contrôle est arrêté"
else
  fail M12 "/ready $r, dépôt $c, anonyme $c_anon"
fi
compose start control >/dev/null 2>&1

# ---------------------------------------------------------------------------- bilan
save_gateway_log
docker rm -f -v "$GW" >/dev/null 2>&1
leaks="$(grep -cE 'ghs_|Bearer [A-Za-z0-9]' "$WORK/gateway.log")"
echo
echo "Journal de la passerelle : $WORK/gateway.log ($(wc -l <"$WORK/gateway.log" | tr -d ' ') lignes, $leaks occurrence(s) de jeton)"
[ "$leaks" = 0 ] || fail B10 "jeton présent dans le journal de la passerelle"

expected="M01 M02 M03 M04 M05 M06 M07 M08 M09 M10 M11 M12"
missing=""
for m in $expected; do
  case " $PASSED " in *" $m "*) ;; *) missing="$missing $m" ;; esac
done
if [ -z "$FAILED" ] && [ -z "$missing" ]; then
  echo "Banc multi-locataire : M01 à M12 réussis."
  exit 0
fi
echo "Banc multi-locataire : échecs :${FAILED:- aucun} ; non réussis :${missing}" >&2
exit 1
