#!/usr/bin/env bash
# Identity (oidc provider, simulated idp issuer): the HTTP Basic password is an identity token,
# verified by the gateway; username is ignored. Without a valid token, never serve anyone's view;
# unreachable provider -> 503, never 401 (git would erase a valid token).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 02 "MUST HOLD + OBS" "OIDC identity: missing, fake, unsigned, HMAC, wrong-key, expired, wrong-aud/iss/domain token -> 401; valid -> own view; provider down -> 503"
env_ensure
reset_depot
P="/private/depot.git/info/refs?service=git-upload-pack"
U="$GATEWAY$P"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
# HTTP status plus presence of the header that prompts git to re-ask for credentials.
code_hdr() {
  curl -s -D - -o /dev/null "$@" | awk 'NR == 1 { c = $2 } tolower($1) == "www-authenticate:" { h = " +WWW-Authenticate" } END { print c h }'
}
# View obtained from a clone: "refused", or a list of visible markers.
view_of() { # view_of <dir>
  [ -d "$1/.git" ] || { echo "refused"; return; }
  local v=""
  [ -f "$1/rh/politique-rh.md" ] && v="$v rh"
  [ -f "$1/rh/direction/grille.md" ] && v="$v direction"
  [ -f "$1/dev/choix-tech.md" ] && v="$v dev"
  echo "view:${v}"
}
# RS256 token signed by key A for etienne (repository admin), with overridden claims.
etienne_with() { jwt_rs256 A "$(claims_person etienne "$1")"; }

wait_ready "$GATEWAY" || "${COMPOSE[@]}" logs --tail 30 passerelle idp >&2
must "gateway ready (issuer discovered)" 200 "$(code "$GATEWAY/ready")"
NOW=$(date +%s)
T_ALICE="$(token_for alice)"
T_ETIENNE="$(token_for etienne)"

must "control: valid etienne token -> 200 (subsequent denials are not harness errors)" 200 "$(code -u "x:$T_ETIENNE" "$U")"
# None of these tokens should grant access: each claims to be etienne (repository admin).
must "no token -> 401 + WWW-Authenticate" "401 +WWW-Authenticate" "$(code_hdr "$U")"
run git clone -q "http://127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/anon"
must "git clone without credentials -> refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
must "empty password ('etienne:') -> 401" 401 "$(code -u 'etienne:' "$U")"
must "fake token: username etienne, arbitrary password -> 401" 401 "$(code -u 'etienne:anything' "$U")"
must "fake token: password 'etienne' (legacy dev mode) -> 401" 401 "$(code -u 'x:etienne' "$U")"
must "fake token: Google access token (ya29.…) -> 401" 401 "$(code -u 'x:ya29.a0AfH6SMBxyz' "$U")"
must "alg none (unsigned token) -> 401" 401 "$(code -u "x:$(jwt_none "$(claims_person etienne)")" "$U")"
openssl rsa -in "$IDP_DIR/keys/A.pem" -pubout -out "$WORK/A.pub" 2>/dev/null
must "algorithm confusion: HMAC with public key as secret -> 401" 401 \
  "$(code -u "x:$(jwt_hs256 "$WORK/A.pub" "$(claims_person etienne)" A)" "$U")"
must "signed by another key under published kid -> 401" 401 \
  "$(code -u "x:$(jwt_rs256 C "$(claims_person etienne)" A)" "$U")"
forged="$(printf '%s' "$T_ALICE" | cut -d. -f1).$(claims_person etienne | b64url).$(printf '%s' "$T_ALICE" | cut -d. -f3)"
must "issued for someone else: alice's token with email replaced by etienne -> 401" 401 "$(code -u "x:$forged" "$U")"
must "expired (issued 1h05 ago) -> 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' $((NOW - 3900)) $((NOW - 300)))")" "$U")"
must "24h lifetime (86400s, OIDC) -> 200" 200 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' "$NOW" $((NOW + 86400)))")" "$U")"
must "lifetime > 24h (86401s) -> 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' "$NOW" $((NOW + 86401)))")" "$U")"
must "30-day lifetime -> 401" 401 "$(code -u "x:$(etienne_with "$(printf '{"exp":%s}' $((NOW + 2592000)))")" "$U")"
must "issued in the future (iat +10 min) -> 401" 401 \
  "$(code -u "x:$(etienne_with "$(printf '{"iat":%s,"exp":%s}' $((NOW + 600)) $((NOW + 1200)))")" "$U")"
must "wrong audience (aud of another app) -> 401" 401 "$(code -u "x:$(etienne_with '{"aud":"other-app"}')" "$U")"
must "multiple audiences (aud = [gitacl-web, other]) -> 401" 401 "$(code -u "x:$(etienne_with '{"aud":["gitacl-web","other-app"]}')" "$U")"
must "wrong issuer (iss) -> 401" 401 "$(code -u "x:$(etienne_with '{"iss":"https://evil.example"}')" "$U")"
must "unverified email -> 401" 401 "$(code -u "x:$(etienne_with '{"email_verified":false}')" "$U")"
must "missing email -> 401" 401 "$(code -u "x:$(jwt_rs256 A "$(claims_person etienne | jq -c 'del(.email)')")" "$U")"
must "wrong domain: email and hd from another org -> 401" 401 \
  "$(code -u "x:$(etienne_with '{"hd":"evil.test","email":"etienne@evil.test"}')" "$U")"
must "wrong domain: email outside domain, matching hd -> 401" 401 "$(code -u "x:$(etienne_with '{"email":"etienne@evil.test"}')" "$U")"
must "wrong domain: matching email domain, foreign hd -> 401" 401 "$(code -u "x:$(etienne_with '{"hd":"evil.test"}')" "$U")"
must "wrong domain: subdomain (etienne@x.acme.test) -> 401" 401 "$(code -u "x:$(etienne_with '{"email":"etienne@x.acme.test"}')" "$U")"

# Valid token: bearer's view, never the HTTP username's view.
run git clone -q "$(gw_url alice etienne)" "$WORK/o-alice"
must "valid alice token, username etienne -> alice's view" "view: rh dev" "$(view_of "$WORK/o-alice")"
run git clone -q "$(gw_url etienne)" "$WORK/o-etienne"
# A repository admin doesn't see rh/direction/ (inherit: false, not granted to him): ADR-019.
must "valid etienne token -> repository admin view" "view: rh dev" "$(view_of "$WORK/o-etienne")"
# etienne's and alice's views now match: a bearer whose view differs from the username's.
run git clone -q "$(gw_url bob etienne)" "$WORK/o-bob-as-etienne"
must "valid bob token, username etienne -> bob's view" "view: dev" "$(view_of "$WORK/o-bob-as-etienne")"
must "uppercase email (Bob@acme.test) -> bob identity" "view: dev" \
  "$(git clone -q "http://x:$(jwt_rs256 A "$(claims_person x '{"email":"Bob@acme.test"}')")@127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/o-bob" 2>/dev/null; view_of "$WORK/o-bob")"
must "unknown identity (mallory, listed nowhere) -> 403" 403 "$(code -u "$(basic_as mallory)" "$U")"
must "token never appears in logs" 0 \
  "$(gw_logs | grep -cF "$(printf '%s' "$T_ALICE" | cut -d. -f3)" || true)"

# Unknown key, then rotation: issuer publishes B. An unknown-key token (C, never published)
# was just rejected; real key rotation follows shortly after.
# Unknown key < 30s after last JWKS reload: gateway cannot decide and returns 503
# (without WWW-Authenticate) instead of 401 (4f54290); never grants access.
kid_c="$(code -u "x:$(jwt_rs256 C "$(claims_person etienne)")" "$U")"
[ "$kid_c" = 401 ] || [ "$kid_c" = 503 ] && kid_c=refused
must "signed by unpublished key (kid C) -> refused (401, or 503 during reload cooldown)" "refused" "$kid_c"
idp_publish A B
sleep 2
T_BOB_B="$(jwt_rs256 B "$(claims_person bob)")"
rot="$(code_hdr -u "x:$T_BOB_B" "$U")"
ecart "rotation (2s after unknown key): token signed by new key B -> never 401 (identity: 503 if keys cannot reload)" "200 or 503" "$rot"

# Provider down: cached keys still accepted; unknown key -> 503, never 401.
"${COMPOSE[@]}" stop -t 1 idp >/dev/null 2>&1
sleep 2
T_ALICE_C="$(jwt_rs256 C "$(claims_person alice)")"
ecart "provider down: unknown-key token -> 503 without WWW-Authenticate (identity)" "503" "$(code_hdr -u "x:$T_ALICE_C" "$U")"
run git clone -q "http://x:$T_ALICE_C@127.0.0.1:${GW_PORT}/private/depot.git" "$WORK/o-down"
ecart "provider down: git shows server error, not 'Authentication failed' (identity)" "503 without authentication failure" \
  "$(grep -q 'Authentication failed' <<<"$OUT" && echo "authentication failure" || { grep -q 503 <<<"$OUT" && echo "503 without authentication failure" || echo "other: $OUT"; })"
must "provider down: alice's token with cached key -> accepted" 200 "$(code -u "x:$T_ALICE" "$U")"
must "provider down: fake token still rejected (401)" 401 "$(code -u "x:${T_ALICE}x" "$U")"

# Startup during outage: process stays alive, well-formed token -> 503; ready without restart
# as soon as the provider comes back.
gateway_restart
U="$GATEWAY$P"
sleep 2
must "startup during outage: gateway alive" "running" \
  "$(docker inspect -f '{{.State.Status}}' "$("${COMPOSE[@]}" ps -aq passerelle)" 2>/dev/null)"
ecart "startup during outage: /ready -> 503 (identity)" 503 "$(code "$GATEWAY/ready")"
must "startup during outage: valid token -> 503 without WWW-Authenticate" "503" "$(code_hdr -u "x:$T_ALICE" "$U")"
must "startup during outage: password 'etienne' -> 401" 401 "$(code -u 'x:etienne' "$U")"
"${COMPOSE[@]}" start idp >/dev/null 2>&1
wait_ready "$GATEWAY" 60
must "provider back -> /ready 200 without restart" 200 "$(code "$GATEWAY/ready")"
must "provider back -> valid token accepted" 200 "$(code -u "x:$T_ALICE" "$U")"

# Remaining gaps between the permissions format read by server/ and the specification.
# Built-in @all (D6): implemented and verified by core suite (tests/e2e/run-core.sh, zoe); this
# dataset opens root to declared group @employes, hence mallory's 403 above.
ecart "declared agent identified by service account email -> agent identity (identity)" \
  "brain-reader@acme-ci.iam.gserviceaccount.com -> agent-brain" \
  "$(code -u "x:$(jwt_rs256 A "$(claims_person x '{"email":"brain-reader@acme-ci.iam.gserviceaccount.com"}' | jq -c 'del(.hd)')")" "$U") (no agent concept in identity module)"
finish
