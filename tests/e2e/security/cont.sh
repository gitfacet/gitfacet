# shellcheck shell=bash
# Bloc CONT — exécution réelle du conteneur durci (remediation-plan.md § 8.4).
#
# Image : SECURITY_IMAGE, sinon construite par dist/assemble.sh + docker build (git-acl-dist:security).
# Le conteneur « gitacl-sec » est démarré à la demande par cont_up (commande exacte du § 8.4, /tmp
# entier en noexec) ; T-CONT-09 l'arrête, le suivant le relance.

CONT=gitacl-sec
CONT_LOG="$WORK/container.log"

cont_image() {
  if [ -n "${SECURITY_IMAGE:-}" ]; then return 0; fi
  SECURITY_IMAGE=git-acl-dist:security
  if [ -z "${SECURITY_IMAGE_BUILT:-}" ]; then
    echo "Construction de ${SECURITY_IMAGE}…"
    rm -rf "$WORK/dist"
    if ! "$REPO_ROOT/dist/assemble.sh" "$WORK/dist" >"$WORK/assemble.log" 2>&1 \
      || ! docker build -q -t "$SECURITY_IMAGE" "$WORK/dist" >"$WORK/build.log" 2>&1; then
      tail -20 "$WORK/assemble.log" "$WORK/build.log" >&2; return 1
    fi
    SECURITY_IMAGE_BUILT=1
  fi
}
# cont_save_logs : journal du conteneur conservé pour T-FUITE-05.
cont_save_logs() { docker logs "$CONT" >>"$CONT_LOG" 2>&1; }
cont_running() { [ "$(docker inspect -f '{{.State.Running}}' "$CONT" 2>/dev/null)" = true ]; }
# cont_up : conteneur prêt ; CONT_GW, CONT_URL ; CONT_READY_S = secondes jusqu'à /ready (démarrage).
cont_up() {
  if cont_running && [ -n "${CONT_GW:-}" ]; then return 0; fi
  cont_image || return 1
  if docker inspect "$CONT" >/dev/null 2>&1; then cont_save_logs; docker rm -f "$CONT" >/dev/null 2>&1; fi
  local t0=$SECONDS port i
  docker run -d --name "$CONT" \
    --read-only \
    --tmpfs /tmp:rw,noexec,nosuid,nodev,size=512m,uid=2001,gid=2001,mode=0700 \
    --cap-drop=ALL \
    --security-opt=no-new-privileges:true \
    --user 2001:2001 \
    --pids-limit 256 --memory 1g \
    --network "${PROJECT}_default" \
    -p 127.0.0.1::8080 \
    -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
    -e GITACL_REPO=private/depot -e UPSTREAM_BACKEND=local-git \
    -e JOSH_REMOTE=http://upstream:80 \
    -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN="$MARK_CORE_TOKEN" \
    "$SECURITY_IMAGE" >/dev/null || return 1
  port="$(docker port "$CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
  CONT_GW="http://127.0.0.1:$port"; CONT_URL="$CONT_GW/private/depot.git"
  for i in $(seq 1 120); do
    [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$CONT_GW/ready")" = 200 ] && break
    cont_running || break
    sleep 0.5
  done
  CONT_READY_S=$((SECONDS - t0))
  [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$CONT_GW/ready")" = 200 ] || {
    echo "conteneur pas prêt (${i} essais) :" >&2; docker logs "$CONT" 2>&1 | tail -20 >&2; return 1; }
}
cx() { docker exec "$CONT" "$@"; }
# with_cont <commande…> : exécute une fonction du banc à travers le conteneur.
with_cont() {
  local u="$URL" g="$GW"
  URL="$CONT_URL"; GW="$CONT_GW"
  "$@"
  URL="$u"; GW="$g"
}

sc_T_CONT_01() {
  cont_up || { ko "démarrage du conteneur"; return; }
  if [ "${CONT_READY_S:-0}" -lt 60 ]; then ok; else ko "/ready après ${CONT_READY_S} s (< 60 s attendu)"; fi
  local ro caps sec
  ro="$(docker inspect -f '{{.HostConfig.ReadonlyRootfs}}' "$CONT")"
  caps="$(docker inspect -f '{{json .HostConfig.CapDrop}}' "$CONT")"
  sec="$(docker inspect -f '{{json .HostConfig.SecurityOpt}}' "$CONT")"
  if [ "$ro" = true ]; then ok; else ko "ReadonlyRootfs=$ro"; fi
  case "$caps" in *ALL*) ok ;; *) ko "CapDrop=$caps" ;; esac
  case "$sec" in *no-new-privileges*) ok ;; *) ko "SecurityOpt=$sec" ;; esac
}
sc_T_CONT_02() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local u cap nnp
  u="$(cx id -u | tr -d '\r')"
  cap="$(cx grep CapEff /proc/1/status | awk '{print $2}')"
  nnp="$(cx grep NoNewPrivs /proc/1/status | awk '{print $2}')"
  if [ "$u" = 2001 ]; then ok; else ko "id -u = $u"; fi
  if [ "$cap" = 0000000000000000 ]; then ok; else ko "CapEff = $cap"; fi
  if [ "$nnp" = 1 ]; then ok; else ko "NoNewPrivs = $nnp"; fi
}
sc_T_CONT_03() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local f
  for f in /usr/local/bin/x /home/git/x /etc/x; do
    if cx touch "$f" 2>/dev/null; then ko "écriture possible : $f"; else ok; fi
  done
}
sc_T_CONT_04() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local ports; ports="$(docker port "$CONT" | sed 's/ ->.*//' | sort -u | tr '\n' ' ')"
  if [ "$ports" = "8080/tcp " ]; then ok; else ko "ports publiés : $ports"; fi
  local resp
  resp="$(compose exec -T upstream sh -c \
    "wget -S -q -O /dev/null 'http://$CONT:18000/private/depot.git/info/refs?service=git-upload-pack' 2>&1 || true")"
  case "$resp" in *" 401"*) ok ;; *) ko "josh sans jeton depuis le réseau : pas de 401" "$resp" ;; esac
}
sc_T_CONT_05() {
  cont_up || { ko "démarrage du conteneur"; return; }
  with_cont clone alice a; expect_rc0 "clone alice (conteneur)"
  with_cont clone claire c; expect_rc0 "clone claire (conteneur)"
  with_cont sc_T_SHA_06
  # Push accepté de bob dans dev/ : prouve que josh fonctionne avec /tmp en noexec.
  with_cont clone bob b2
  put b2 dev/conteneur.md "écrit à travers le conteneur"; commit b2 "conteneur"
  with_cont push bob b2
  if [ "$RC" -eq 0 ] && up_has dev/conteneur.md; then ok; else ko "push accepté de bob (conteneur)" "$OUT"; fi
  put b2 rh/conteneur.md "interdit"; commit b2 "rh"
  local h; h="$(up_head)"
  with_cont push bob b2
  expect_rcfail "push de bob dans rh/ (conteneur)"
  if [ "$(up_head)" = "$h" ]; then ok; else ko "push refusé : amont modifié"; fi
  # shellcheck disable=SC2034 # BASE : tête de référence lue par T-SHA-01 et T-PUSH-01
  BASE="$(up_head)"
  with_cont sc_T_SHA_01
  with_cont sc_T_PUSH_01
}
sc_T_CONT_06() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local f; f="$(cx find / -xdev -type f -perm /6000 2>/dev/null)"
  if [ -z "$f" ]; then ok; else ko "binaires setuid/setgid : $f"; fi
}
sc_T_CONT_07() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local u hc st i
  u="$(docker inspect --format '{{.Config.User}}' "$SECURITY_IMAGE")"
  hc="$(docker inspect --format '{{json .Config.Healthcheck}}' "$SECURITY_IMAGE")"
  if [ "$u" = 2001:2001 ]; then ok; else ko "utilisateur de l'image : $u"; fi
  case "$hc" in *Test*) ok ;; *) ko "sonde absente : $hc" ;; esac
  for i in $(seq 1 60); do
    st="$(docker inspect -f '{{.State.Health.Status}}' "$CONT" 2>/dev/null)"
    [ "$st" = healthy ] && break; sleep 1
  done
  if [ "$st" = healthy ]; then ok; else ko "état de santé : $st"; fi
}
sc_T_CONT_08() {
  cont_up || { ko "démarrage du conteneur"; return; }
  local line d
  for d in /tmp/git-acl /tmp/josh-data /tmp/git-acl/pushes; do
    line="$(cx ls -ldn "$d" 2>&1)"
    case "$line" in "drwx------ "*" 2001 "*) ok ;; *) ko "$d : $line" ;; esac
  done
}
sc_T_CONT_10() {
  cont_up || { ko "démarrage du conteneur"; return; }
  docker logs "$CONT" >"$WORK/cont10.log" 2>&1
  assert_no_marker "journal du conteneur" "$WORK/cont10.log"
  if grep -q 'TRACE' "$WORK/cont10.log"; then ko "lignes TRACE dans le journal"; else ok; fi
  if grep '^entrypoint:.*josh' "$WORK/cont10.log" | grep -q '127\.0\.0\.1'; then
    ko "la ligne de démarrage de josh annonce 127.0.0.1" "$(grep '^entrypoint:.*josh' "$WORK/cont10.log")"
  else ok; fi
  if grep -q 'josh-proxy écoute sur toutes les interfaces' "$WORK/cont10.log"; then ok
  else ko "avertissement « toutes les interfaces » absent"; fi
}
sc_T_CONT_11() {
  local p
  for p in "" compose; do
    (cd "$REPO_ROOT/dist" && docker compose -f docker-compose.yml ${p:+--profile "$p"} config --format json) \
      >"$WORK/compose-$p.json" 2>"$WORK/compose-$p.err" || { ko "compose config ($p)" "$(cat "$WORK/compose-$p.err")"; continue; }
    local res
    res="$(python3 - "$WORK/compose-$p.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
bad = []
for name, s in d.get("services", {}).items():
    if s.get("read_only") is not True: bad.append(f"{name}: read_only")
    if s.get("cap_drop") != ["ALL"]: bad.append(f"{name}: cap_drop")
    if "no-new-privileges:true" not in (s.get("security_opt") or []): bad.append(f"{name}: no-new-privileges")
    if not any(str(t).startswith("/tmp:") or str(t) == "/tmp" for t in (s.get("tmpfs") or [])): bad.append(f"{name}: tmpfs /tmp")
    if not str(s.get("user", "")).replace(":", "").isdigit(): bad.append(f"{name}: user")
print(" ".join(bad) or "ok", len(d.get("services", {})))
PY
)"
    case "$res" in "ok "*) ok ;; *) ko "compose (profil « ${p:-défaut} ») : $res" ;; esac
  done
}
# Doit rester le dernier du bloc : arrête le conteneur (relancé à la demande ensuite).
sc_T_CONT_09() {
  cont_up || { ko "démarrage du conteneur"; return; }
  g alice clone -q "$CONT_URL" "$WORK/c/$SC/arret" >/dev/null 2>&1 &
  local cl=$! t0 dt rc since
  sleep 0.3
  since="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  t0="$(now_ms)"
  docker stop -t 10 "$CONT" >/dev/null
  dt=$(($(now_ms) - t0))
  wait "$cl" 2>/dev/null
  rc="$(docker inspect -f '{{.State.ExitCode}}' "$CONT")"
  if [ "$dt" -lt 10000 ]; then ok; else ko "arrêt en ${dt} ms (< 10 s attendu)"; fi
  case "$rc" in 0|143) ok ;; *) ko "code de sortie $rc (0 ou 143 attendu)" ;; esac
  # Journal de l'arrêt seulement (les refus attendus des tests précédents contiennent « fatal »).
  docker logs --since "$since" "$CONT" >"$WORK/cont09.log" 2>&1
  if grep -i -E 'panic|segfault|fatal' "$WORK/cont09.log" >/dev/null; then
    ko "message anormal à l'arrêt" "$(grep -i -E 'panic|segfault|fatal' "$WORK/cont09.log")"
  else ok; fi
  CONT_GW=""
}
