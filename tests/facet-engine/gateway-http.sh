#!/usr/bin/env bash
# Run the live gateway Smart-HTTP facet benchmark against a writable local upstream.
set -euo pipefail
ROOT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
PROFILE=${PROFILE:-quick}
SEED=${SEED:-43914}
IMAGE=${GATEWAY_IMAGE:-git-acl-dist:load}
PROJECT=${GATEWAY_HTTP_PROJECT:-gitfacet-gateway-http-$$_${RANDOM}}
OUT=${GATEWAY_HTTP_OUT:-$ROOT_DIR/tests/e2e/.work/facet-gateway-http/fixture}
REPORT=${GATEWAY_HTTP_REPORT:-$ROOT_DIR/tests/e2e/.work/facet-gateway-http/benchmark.json}
STORAGE=${GATEWAY_HTTP_STORAGE:-gitfacet-gateway-http-$$_${RANDOM}-storage}
LOG=${GATEWAY_HTTP_LOG:-$ROOT_DIR/tests/e2e/.work/facet-gateway-http/gateway.log}
VERSIONS=(--env-file "$ROOT_DIR/tests/phase0/versions.env" --env-file "$ROOT_DIR/tests/e2e/load/versions.env")
COMPOSE=(docker compose -p "$PROJECT" "${VERSIONS[@]}" -f "$ROOT_DIR/tests/e2e/load/compose.yaml")
CONT="$PROJECT-gateway"
GW=""
LOG_PID=""
EARLY_DIR=""
EARLY_READ_SECONDS=""
AUTO_STORAGE=0
AUTO_OUT=0
[ -n "${GATEWAY_HTTP_STORAGE:-}" ] || AUTO_STORAGE=1
[ -n "${GATEWAY_HTTP_OUT:-}" ] || AUTO_OUT=1

cleanup() {
  set +e
  [ -n "$LOG_PID" ] && kill "$LOG_PID" 2>/dev/null
  [ -n "$LOG_PID" ] && wait "$LOG_PID" 2>/dev/null
  [ -n "$EARLY_DIR" ] && rm -rf "$EARLY_DIR"
  # The distributable also declares an anonymous /cache volume.
  docker rm -fv "$CONT" >/dev/null 2>&1
  "${COMPOSE[@]}" down -v --remove-orphans >/dev/null 2>&1
  if [ "$AUTO_STORAGE" -eq 1 ]; then docker volume rm -f "$STORAGE" >/dev/null 2>&1; fi
  if [ "$AUTO_OUT" -eq 1 ]; then rm -rf "$OUT"; fi
}
trap cleanup EXIT INT TERM

free_kib="$(df -Pk /System/Volumes/Data 2>/dev/null | awk 'NR==2 {print $4+0}' || true)"
[ -n "$free_kib" ] || free_kib="$(df -Pk / | awk 'NR==2 {print $4+0}' || true)"
if [ -n "$free_kib" ] && [ "$free_kib" -lt 5242880 ]; then
  echo "less than 5 GiB is free on /System/Volumes/Data" >&2
  exit 1
fi
mkdir -p "$OUT" "$(dirname "$REPORT")" "$(dirname "$LOG")"
docker volume create "$STORAGE" >/dev/null

if [ ! -s "$OUT/manifest.json" ] || [ ! -d "$OUT/repo.git" ]; then
  "$ROOT_DIR/tests/facet-engine/run.sh" --profile "$PROFILE" --seed "$SEED" --out "$OUT" --generate-only
fi
"${COMPOSE[@]}" up -d --build --quiet-pull upstream
"${COMPOSE[@]}" exec -T -u lighttpd upstream new-repo private depot >/dev/null 2>&1
git --git-dir="$OUT/repo.git" bundle create "$OUT/seed.bundle" main
"${COMPOSE[@]}" exec -T -u lighttpd upstream sh -c 'cat >/tmp/seed.bundle && git -C /srv/private/depot.git fetch -q /tmp/seed.bundle +main:refs/heads/main && rm -f /tmp/seed.bundle' <"$OUT/seed.bundle"

rm -f "$LOG"
docker run -d --name "$CONT" --label gitfacet.load.gateway=true --read-only \
  --tmpfs /tmp:rw,noexec,nosuid,nodev,size=3g,uid=2001,gid=2001,mode=0700 \
  --cap-drop=ALL --security-opt=no-new-privileges:true --user 2001:2001 \
  --pids-limit 512 --memory "${GATEWAY_MEMORY:-4g}" --network "${PROJECT}_default" \
  -p 127.0.0.1::8080 --mount "type=volume,source=$STORAGE,target=/tmp/git-acl" \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 -e GITACL_REPO=private/depot \
  -e UPSTREAM_BACKEND=local-git -e GITACL_UPSTREAM_URL=http://upstream:80 \
  -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
  -e GITACL_CACHE_DIR=/tmp/git-acl -e GITACL_STATE_DIR=/tmp/git-acl \
  -e GITACL_PUSHES_PER_MINUTE=600 "$IMAGE" >/dev/null
if [ -n "${GATEWAY_RESOURCE_REPORT:-}" ]; then
  bash "$ROOT_DIR/tests/facet-engine/resource-report.sh" "$GATEWAY_RESOURCE_REPORT"
fi
port=$(docker port "$CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | sed -n '1p')
GW="http://127.0.0.1:$port"
for _ in $(seq 1 240); do
  [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready" 2>/dev/null)" = 200 ] && break
  sleep 0.5
done
[ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready")" = 200 ] || { docker logs "$CONT" >&2; exit 1; }
docker logs -f "$CONT" >"$LOG" 2>&1 & LOG_PID=$!

# Verify the complete writable path before spending time on the security probes and matrix.
# This catches upstream ownership and service-token failures at the first real write.
EARLY_DIR="$(mktemp -d)"
early_read_started="$(python3 -c 'import time; print(time.perf_counter())')"
if ! early_error=$(git clone --quiet "http://admin:x@127.0.0.1:$port/private/depot.git" "$EARLY_DIR/repo" 2>&1); then
  echo "gateway-http early writable push failed" >&2
  printf '%s\n' "$early_error" >&2
  docker logs "$CONT" 2>&1 | grep -Ei 'service token|upstream|push|write' | tail -50 >&2 || true
  exit 1
fi
EARLY_READ_SECONDS="$(python3 -c 'import time,sys; print(f"{time.perf_counter()-float(sys.argv[1]):.6f}")' "$early_read_started")"
if ! early_error=$(git -C "$EARLY_DIR/repo" config user.name GatewaySmoke \
  && git -C "$EARLY_DIR/repo" config user.email gateway-smoke@example.test \
  && printf 'gateway-http smoke %s\n' "$$" >"$EARLY_DIR/repo/gateway-http-smoke-$$.txt" \
  && git -C "$EARLY_DIR/repo" add . \
  && git -C "$EARLY_DIR/repo" commit -q -m gateway-http-smoke \
  && git -C "$EARLY_DIR/repo" push --quiet origin HEAD:main 2>&1); then
  echo "gateway-http early writable push failed" >&2
  printf '%s\n' "$early_error" >&2
  docker logs "$CONT" 2>&1 | grep -Ei 'service token|upstream|push|write' | tail -50 >&2 || true
  exit 1
fi
python3 "$ROOT_DIR/tests/facet-engine/bench.py" --profile "$PROFILE" --mode gateway-http \
  --gateway-url "$GW/private/depot.git" --gateway-storage /tmp/git-acl --gateway-container "$CONT" --gateway-log "$LOG" \
  --gateway-first-read-seconds "$EARLY_READ_SECONDS" --gateway-first-read-caller admin \
  --out "$OUT" --report-out "$REPORT" --repeats "${GATEWAY_SAMPLES:-3}" \
  --probe-count "${GATEWAY_PROBE_COUNT:-100000}"
