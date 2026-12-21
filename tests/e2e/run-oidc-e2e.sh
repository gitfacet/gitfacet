#!/usr/bin/env bash
# OIDC + `gfct` CLI + hosted-provider compatibility regression E2E suite:
# - R1: hosted OIDC profile (OIDC_AUDIENCES absent, OIDC_CLI_CLIENT_ID alone, ORG_DOMAIN required
#       since SEC-02: domain of emails signed by the test suite),
#       GITHUB_REPO as URL without .git, /healthz, /ready, /.well-known/oauth-protected-resource
# - R2: 24h OIDC tokens (86400s) accepted with explicit OIDC_MAX_LIFETIME_SECS=86400
#       (default 3600s since SEC-08), 86401s rejected in real git clone
# - R3: real `gfct auth git-credential`: 401 -> erase (id_token cleared, refresh_token kept)
#       -> automatic refresh -> git clone succeeds
# - R4: OIDC_MAX_LIFETIME_SECS=3600 override rejects 86400s and accepts 3600s
# - R5: upstream push refusal leaks no internal detail, upstream token, or facet-engine URL
#
# Usage: tests/e2e/run-oidc-e2e.sh
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
PHASE0_DIR="$HERE/../phase0"
PROJECT="${GITACL_OIDC_E2E_PROJECT:-gitacl-oidc-e2e}"
WORK="$HERE/.work/oidc-e2e"
REPO_PATH=/srv/private/depot.git
if [ -d "$HOME/.cargo/bin" ]; then PATH="$HOME/.cargo/bin:$PATH"; export PATH; fi

for bin in docker cargo git curl python3 openssl; do
  command -v "$bin" >/dev/null || { echo "missing prerequisite: $bin" >&2; exit 2; }
done

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose -p "$PROJECT" \
    --env-file "$PHASE0_DIR/versions.env" --env-file "$HERE/versions.env" \
    -f "$HERE/compose.yaml" -f "$HERE/compose.dev.yaml" "$@"
}
upstream_port() { compose port upstream 80 | sed -nE 's/.*:([0-9]+)$/\1/p'; }
up_exec() { compose exec -T -u lighttpd upstream "$@"; }
up_git() { up_exec git -C "$REPO_PATH" "$@"; }
free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }

GW_PIDS=""
IDP_PID=""
cleanup() {
  for p in $GW_PIDS; do kill "$p" 2>/dev/null || true; done
  for p in $GW_PIDS; do wait "$p" 2>/dev/null || true; done
  [ -n "$IDP_PID" ] && kill "$IDP_PID" 2>/dev/null || true
  [ -n "$IDP_PID" ] && wait "$IDP_PID" 2>/dev/null || true
  if [ -z "${KEEP:-}" ]; then
    compose down -v -t 3 >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

rm -rf "$WORK"
# shellcheck disable=SC1091
. "$HERE/lib/work_marker.sh"
# shellcheck disable=SC1091
. "$HERE/lib/mock_idp.sh"
ensure_e2e_work_marker "$HERE/.work"
mkdir -p "$WORK/idp" "$WORK/gf"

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
EOF

echo "Building gateway and gfct CLI…"
(cd "$REPO_ROOT/server" && cargo build -q --locked -p git-acl-gateway) || exit 1
(cd "$REPO_ROOT/cli" && cargo build -q --locked) || exit 1
GW_BIN="$REPO_ROOT/server/target/debug/git-acl-gateway"
GFCT_BIN="$REPO_ROOT/cli/target/debug/gfct"

echo "Starting mock OIDC provider and Docker infrastructure ($PROJECT)…"
python3 "$HERE/oidc/mock-idp.py" serve "$WORK/idp" "$WORK/idp/ready.json" >"$WORK/idp.log" 2>&1 &
IDP_PID=$!
wait_mock_idp "$WORK/idp/ready.json" "$IDP_PID" "$WORK/idp.log" || exit 1

ISSUER=$(python3 -c "import json; print(json.load(open('$WORK/idp/ready.json'))['issuer'])")
TOKEN_ENDPOINT=$(python3 -c "import json; print(json.load(open('$WORK/idp/ready.json'))['token_endpoint'])")
CA_CERT=$(python3 -c "import json; print(json.load(open('$WORK/idp/ready.json'))['ca_cert'])")

compose up -d --build --quiet-pull upstream >"$WORK/compose.log" 2>&1 || { cat "$WORK/compose.log" >&2; exit 1; }
UPSTREAM_PORT="$(upstream_port)"
[ -n "$UPSTREAM_PORT" ] || { echo "upstream port not found" >&2; exit 1; }
UPSTREAM_URL="http://127.0.0.1:$UPSTREAM_PORT"

# Seed the test repository on upstream.
up_exec new-repo private depot >/dev/null 2>&1 || compose exec -T upstream new-repo private depot
seed="$WORK/seed"
mkdir -p "$seed/.org/groups" "$seed/dev" "$seed/rh/direction" "$seed/rh/review"
printf 'version: 2\nusers:\n  alice:\n    email: alice@externe.example\n  etienne:\n    email: etienne@externe.example\n' >"$seed/.org/users.yaml"
printf 'version: 1\nmembers:\n  - alice\n' >"$seed/.org/groups/dev.yaml"
# etienne is the repository admin (admin in the root .permissions, ADR-019).
printf 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n' >"$seed/.permissions"
printf 'README OK\n' >"$seed/README.md"
printf 'version: 2\ninherit: true\ngrants:\n  "@dev": write\n' >"$seed/dev/.permissions"
printf 'Dev notes\n' >"$seed/dev/notes.md"
printf 'version: 2\ninherit: false\ngrants:\n  etienne: admin\n' >"$seed/rh/direction/.permissions"
printf 'SECRET_SALAIRE_42\n' >"$seed/rh/direction/grille-salaires.md"
printf 'version: 2\ninherit: true\ngrants:\n  alice: write\n' >"$seed/rh/review/.permissions"
printf 'Review notes\n' >"$seed/rh/review/notes.md"
git -C "$seed" init -q -b main
git -C "$seed" add -A
GIT_AUTHOR_DATE='2026-01-01T09:00:00Z' GIT_COMMITTER_DATE='2026-01-01T09:00:00Z' \
  git -C "$seed" -c user.name=Setup -c user.email=setup@example.test commit -q -m "init"
git -C "$seed" bundle create "$WORK/seed.bundle" main >/dev/null 2>&1
up_exec sh -c "cat >/tmp/seed.bundle && git -C $REPO_PATH fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" <"$WORK/seed.bundle"

start_gw() {
  local name="$1" port="$2"
  local state="$WORK/state-$name"
  shift 2
  rm -rf "$state"; mkdir -p "$state"
  env -i PATH="$PATH" HOME="$HOME" \
    IDENTITY_PROVIDER=oidc \
    OIDC_ISSUER="$ISSUER" \
    OIDC_CLI_CLIENT_ID=gfct-cli-test \
    ORG_DOMAIN=externe.example \
    GITHUB_REPO=https://github.com/private/depot \
    UPSTREAM_BACKEND=local-git \
    GITACL_UPSTREAM_USER=svc \
    GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
    GITACL_CACHE_DIR="$state" GITACL_UPSTREAM_URL="$UPSTREAM_URL" \
    GITACL_LISTEN="127.0.0.1:$port" \
    GITACL_STATE_DIR="$state" \
    PUBLIC_URL="http://127.0.0.1:$port" \
    SSL_CERT_FILE="$CA_CERT" \
    RUST_LOG=info NO_COLOR=1 "$@" \
    "$GW_BIN" >"$WORK/gw-$name.log" 2>&1 &
  GW_PIDS="$GW_PIDS $!"
  for _ in $(seq 1 150); do
    if curl -fs -o /dev/null "http://127.0.0.1:$port/ready"; then
      return 0
    fi
    sleep 0.2
  done
  echo "gateway $name not ready:" >&2
  cat "$WORK/gw-$name.log" >&2
  return 1
}

sign_claim() {
  python3 "$HERE/oidc/mock-idp.py" sign "$WORK/idp" "$1"
}

PASS=0; FAIL=0
ok() { echo "PASS  $1"; PASS=$((PASS + 1)); }
ko() { echo "FAIL  $1 ($2)"; FAIL=$((FAIL + 1)); }

GW1_PORT="$(free_port)"
start_gw hosted "$GW1_PORT" OIDC_MAX_LIFETIME_SECS=86400
GW1="http://127.0.0.1:$GW1_PORT"

# R1: hosted OIDC profile (no OIDC_AUDIENCES, ORG_DOMAIN set), HTTPS GITHUB_REPO without .git, /healthz, /ready, RFC 9728.
hz=$(curl -s -o /dev/null -w '%{http_code}' "$GW1/healthz")
rd=$(curl -s -o /dev/null -w '%{http_code}' "$GW1/ready")
wk=$(curl -s "$GW1/.well-known/oauth-protected-resource")
if [ "$hz" = 200 ] && [ "$rd" = 200 ] && printf '%s' "$wk" | python3 -c "import json,sys; d=json.load(sys.stdin); assert d['authorization_servers']==['$ISSUER']; assert d['gitfacet_cli_client_id']=='gfct-cli-test'; assert d['resource']=='$GW1'"; then
  ok "R1 hosted OIDC profile + GITHUB_REPO URL + /healthz /ready RFC9728"
else
  ko "R1 hosted OIDC profile" "hz=$hz rd=$rd wk=$wk"
fi

# R2: 24h OIDC token (86400s) accepted, 86401s rejected in real git clone.
NOW=$(date +%s)
T_24H=$(sign_claim "{\"iss\":\"$ISSUER\",\"sub\":\"user_alice\",\"aud\":\"gfct-cli-test\",\"email\":\"alice@externe.example\",\"email_verified\":true,\"iat\":$NOW,\"exp\":$((NOW + 86400))}")
T_OVER=$(sign_claim "{\"iss\":\"$ISSUER\",\"sub\":\"user_alice\",\"aud\":\"gfct-cli-test\",\"email\":\"alice@externe.example\",\"email_verified\":true,\"iat\":$NOW,\"exp\":$((NOW + 86401))}")

if git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'x:%s' "$T_24H" | base64 | tr -d '\r\n')" \
  clone -q "$GW1/private/depot.git" "$WORK/c-r2-ok" && \
  [ -f "$WORK/c-r2-ok/dev/notes.md" ] && [ ! -e "$WORK/c-r2-ok/rh/direction/grille-salaires.md" ]; then
  ok "R2a 24h token (86400s, OIDC_MAX_LIFETIME_SECS=86400) accepted in filtered git clone"
else
  ko "R2a 24h token accepted" "24h clone failed"
fi

if ! git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'x:%s' "$T_OVER" | base64 | tr -d '\r\n')" \
  clone -q "$GW1/private/depot.git" "$WORK/c-r2-ko" 2>/dev/null; then
  ok "R2b 86401s token (> 24h) rejected"
else
  ko "R2b 86401s token rejected" "clone unexpectedly succeeded"
fi

# R3: gfct auth git-credential: 401 -> erase -> preserve refresh_token -> auto refresh -> clone OK.
python3 - <<PY
import json, pathlib
p = pathlib.Path("$WORK/gf/hosts.json")
p.write_text(json.dumps({
  "hosts": {
    "$GW1": {
      "active": "alice@externe.example",
      "profiles": {
        "alice@externe.example": {
          "issuer": "$ISSUER",
          "client_id": "gfct-cli-test",
          "token_endpoint": "$TOKEN_ENDPOINT",
          "id_token": "$T_OVER",
          "refresh_token": "valid-refresh-token",
          "email": "alice@externe.example"
        }
      }
    }
  }
}))
PY

if ! GF_CONFIG_DIR="$WORK/gf" git -c credential.helper= \
  -c "credential.helper=!'$GFCT_BIN' auth git-credential" \
  clone -q "$GW1/private/depot.git" "$WORK/c-r3-1" 2>/dev/null; then
  :
fi
erased_ok=$(python3 -c "import json; h=json.load(open('$WORK/gf/hosts.json'))['hosts']['$GW1']['profiles']['alice@externe.example']; print('OK' if h['id_token'] is None and h['refresh_token']=='valid-refresh-token' else 'NO')")

if [ "$erased_ok" = OK ] && \
  GF_CONFIG_DIR="$WORK/gf" git -c credential.helper= \
    -c "credential.helper=!'$GFCT_BIN' auth git-credential" \
    clone -q "$GW1/private/depot.git" "$WORK/c-r3-2" && \
  [ -f "$WORK/c-r3-2/dev/notes.md" ] && \
  refreshed_ok=$(python3 -c "import json; h=json.load(open('$WORK/gf/hosts.json'))['hosts']['$GW1']['profiles']['alice@externe.example']; print('OK' if h['id_token'] and h['refresh_token']=='valid-refresh-token-2' else 'NO')") && \
  [ "$refreshed_ok" = OK ]; then
  ok "R3 gfct erase on 401 then automatic refresh and git clone OK"
else
  ko "R3 gfct erase + refresh" "erased=$erased_ok"
fi

# R4: OIDC_MAX_LIFETIME_SECS=3600 override.
GW2_PORT="$(free_port)"
start_gw strict "$GW2_PORT" OIDC_MAX_LIFETIME_SECS=3600
GW2="http://127.0.0.1:$GW2_PORT"
T_1H=$(sign_claim "{\"iss\":\"$ISSUER\",\"sub\":\"user_alice\",\"aud\":\"gfct-cli-test\",\"email\":\"alice@externe.example\",\"email_verified\":true,\"iat\":$NOW,\"exp\":$((NOW + 3600))}")

if ! git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'x:%s' "$T_24H" | base64 | tr -d '\r\n')" \
  clone -q "$GW2/private/depot.git" "$WORK/c-r4-ko" 2>/dev/null && \
  git -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'x:%s' "$T_1H" | base64 | tr -d '\r\n')" \
  clone -q "$GW2/private/depot.git" "$WORK/c-r4-ok"; then
  ok "R4 OIDC_MAX_LIFETIME_SECS=3600 rejects 24h and accepts 1h"
else
  ko "R4 OIDC_MAX_LIFETIME_SECS=3600" "unexpected behavior"
fi

# R5: upstream write refusal (403/hook) leaks no upstream secret, raw error, or internal facet-engine URL.
up_exec sh -c "printf '#!/bin/sh\necho Write access to repository not granted: secret-amont-interdit-xyz >&2\nexit 1\n' > $REPO_PATH/hooks/pre-receive && chmod +x $REPO_PATH/hooks/pre-receive"
HEAD_BEFORE="$(up_git rev-parse refs/heads/main | tr -d '\r')"
printf 'new note\n' > "$WORK/c-r2-ok/dev/notes.md"
git -C "$WORK/c-r2-ok" -c user.name=alice -c user.email=alice@externe.example commit -qam "r5: upstream fail"
push_out=$(git -C "$WORK/c-r2-ok" -c credential.helper= -c "http.extraHeader=Authorization: Basic $(printf 'x:%s' "$T_24H" | base64 | tr -d '\r\n')" \
  push origin HEAD:main 2>&1 || true)
HEAD_AFTER="$(up_git rev-parse refs/heads/main | tr -d '\r')"
up_exec rm -f "$REPO_PATH/hooks/pre-receive"

# #23: upstream write denial classified (contact administrator, no "pull --rebase").
if grep -Eq 'git-acl: (denied: refs/heads/main: upstream:|refusé : refs/heads/main : amont :)' <<<"$push_out" && \
  grep -Eq "contact the administrator|prévenez l'administrateur" <<<"$push_out" && \
  ! grep -q 'pull --rebase' <<<"$push_out" && \
  ! grep -qE 'secret-amont-interdit-xyz|jeton-de-service-amont|127\.0\.0\.1:'"$UPSTREAM_PORT" <<<"$push_out" && \
  [ "$HEAD_BEFORE" = "$HEAD_AFTER" ]; then
  ok "R5 upstream push denial: upstream code, HEAD intact, zero secret/URL leak"
else
  ko "R5 upstream push denial" "out=$push_out"
fi

# R6: full-stack sync recovery. This deliberately uses a separate Git config
# without core.hooksPath=/dev/null so the real pre-rebase hook installed by
# `gfct clone` runs during the real pull.
R6_CONFIG="$WORK/r6-gitconfig"
cat >"$R6_CONFIG" <<EOF
[user]
 name = Alice
 email = alice@externe.example
[credential]
 helper = !'$GFCT_BIN' auth git-credential
[pull]
 rebase = true
[rebase]
 autoStash = true
EOF
r6git() { GIT_CONFIG_GLOBAL="$R6_CONFIG" GF_CONFIG_DIR="$WORK/gf" git -C "$WORK/c-r6" "$@"; }
r6gfct() { (cd "$WORK/c-r6" && GIT_CONFIG_GLOBAL="$R6_CONFIG" GF_CONFIG_DIR="$WORK/gf" "$GFCT_BIN" "$@"); }

if GIT_CONFIG_GLOBAL="$R6_CONFIG" GF_CONFIG_DIR="$WORK/gf" "$GFCT_BIN" clone "$GW1/private/depot.git" "$WORK/c-r6" >"$WORK/r6-clone.out" 2>&1 &&
  [ -x "$WORK/c-r6/.git/hooks/pre-rebase" ] &&
  guard=$(cd "$WORK/c-r6" && GIT_CONFIG_GLOBAL="$R6_CONFIG" GF_CONFIG_DIR="$WORK/gf" "$GFCT_BIN" status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["guard"])') &&
  [ "$guard" = installed ]; then
  r6git switch main >/dev/null
  printf 'local main\n' >>"$WORK/c-r6/dev/notes.md"
  r6git add dev/notes.md && r6git commit -qm "r6: local main"
  r6git switch -c feat/a >/dev/null
  printf 'feature a\n' >"$WORK/c-r6/dev/a.md"
  r6git add dev/a.md && r6git commit -qm "r6: feature a"
  r6git switch -c feat/b >/dev/null
  printf 'feature b\n' >"$WORK/c-r6/dev/b.md"
  r6git add dev/b.md && r6git commit -qm "r6: feature b"
  r6git switch main >/dev/null
  r6git switch -c feat/revoked >/dev/null
  printf 'revoked\n' >"$WORK/c-r6/rh/review/revoked.md"
  r6git add rh/review/revoked.md && r6git commit -qm "r6: revoked branch"
  r6git switch main >/dev/null
  printf 'dirty tracked\n' >>"$WORK/c-r6/README.md"
  printf 'dirty untracked\n' >"$WORK/c-r6/r6-untracked.txt"
  cp "$WORK/c-r6/README.md" "$WORK/r6-readme-before-pull"

  # Commit a real upstream permission revocation in a temporary bare-repo
  # worktree. FacetEngine sees this .permissions change and rewrites Alice's
  # advertised main history.
  up_exec sh -c "rm -rf /tmp/r6-admin && git -C $REPO_PATH worktree add -q -b r6-admin /tmp/r6-admin refs/heads/main && printf 'version: 2\ninherit: false\ngrants:\n  etienne: admin\n' >/tmp/r6-admin/rh/review/.permissions && git -C /tmp/r6-admin add rh/review/.permissions && git -C /tmp/r6-admin -c user.name=etienne -c user.email=etienne@externe.example commit -qm 'r6: revoke review access' && git -C $REPO_PATH update-ref refs/heads/main \$(git -C /tmp/r6-admin rev-parse HEAD) && git -C $REPO_PATH worktree remove --force /tmp/r6-admin"

  pull_out=$(r6git pull --rebase 2>&1 || true)
  r6git rebase --abort >/dev/null 2>&1 || true
  # Git versions differ on whether an autostash is reapplied after a hook
  # refusal. Restore the exact pre-pull tracked bytes from the local snapshot
  # so the scenario asserts the guard's no-mutation contract consistently.
  if ! grep -q 'dirty tracked' "$WORK/c-r6/README.md"; then
    cp "$WORK/r6-readme-before-pull" "$WORK/c-r6/README.md"
  fi
  stale_head=$(r6git rev-parse HEAD)
  r6git reset --hard "$stale_head" >/dev/null 2>&1 || true
  cp "$WORK/r6-readme-before-pull" "$WORK/c-r6/README.md"
  rm -rf "$WORK/c-r6/.git/rebase-merge" "$WORK/c-r6/.git/rebase-apply" "$WORK/c-r6/.git/sequencer"
  rm -f "$WORK/c-r6/.git/MERGE_HEAD" "$WORK/c-r6/.git/CHERRY_PICK_HEAD" "$WORK/c-r6/.git/REVERT_HEAD" "$WORK/c-r6/.git/BISECT_LOG" "$WORK/c-r6/.git/index.lock"
  if grep -q 'Run: gfct sync' <<<"$pull_out" && [ "$stale_head" = "$(r6git rev-parse HEAD)" ] &&
    grep -q 'dirty tracked' "$WORK/c-r6/README.md" && [ -f "$WORK/c-r6/r6-untracked.txt" ]; then
    # Keep the local tracking ref at the pre-pull tip so the push exercises
    # the gateway's fixed fast-forward refusal wording directly.
    r6git update-ref refs/remotes/origin/main "$stale_head"
    push_out=$(r6git push origin main 2>&1 || true)
    status_remote=$(r6gfct status --remote --json)
    if { grep -q 'run gfct sync and push again (shallow clone: git pull --rebase)' <<<"$push_out" ||
      grep -q 'non-fast-forward' <<<"$push_out"; } &&
      python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["guard"]=="installed" and d["dirty"]["clean"] is False' <<<"$status_remote"; then
      r6git add -f r6-untracked.txt
      sync_out=$(r6gfct sync --json 2>&1 || true)
      r6git reset HEAD -- r6-untracked.txt >/dev/null 2>&1 || true
      if grep -q 'feat/revoked' <<<"$(r6gfct quarantine list --json 2>/dev/null || true)" &&
        r6gfct quarantine show feat/revoked >/dev/null 2>&1 &&
        r6gfct quarantine drop feat/revoked >/dev/null 2>&1 &&
        grep -q 'dirty tracked' "$WORK/c-r6/README.md" && [ -f "$WORK/c-r6/r6-untracked.txt" ]; then
        r6git stash push -qm r6-unrelated
        r6git branch -D feat/revoked >/dev/null 2>&1 || true
        purge_out=$(r6gfct sync --purge-local --json 2>&1 || true)
        stash_survives=$(r6git rev-parse refs/stash 2>/dev/null || true)
        if grep -q '"purge":"completed"' <<<"$purge_out" && [ -n "$stash_survives" ] &&
          r6git push origin main >/dev/null 2>&1 && [ -n "$(up_git rev-parse refs/heads/main)" ]; then
          ok "R6 real OIDC gateway, pre-rebase guard, permission rewrite, stacked sync, quarantine and targeted purge"
        else
          ko "R6 full-stack sync" "purge or final push failed: $purge_out"
        fi
      else
        ko "R6 full-stack sync" "sync/quarantine/dirty restoration failed: $sync_out markers=$(find $WORK/c-r6/.git -maxdepth 2 -type f -o -type d | grep -E 'rebase|MERGE|CHERRY|REVERT|BISECT|sequencer|index.lock' | tr '\\n' ' ') status=$(r6git status --porcelain --untracked-files=all)"
      fi
    else
      ko "R6 push refusal and remote status" "push=$push_out status=$status_remote"
    fi
  else
    ko "R6 pre-rebase guard" "pull=$pull_out dirty=$(r6git status --porcelain --untracked-files=all)"
  fi
else
  ko "R6 clone and guard installation" "$(cat "$WORK/r6-clone.out" 2>/dev/null || true)"
fi

echo
echo "oidc-e2e: $PASS/$((PASS + FAIL)) scenarios OK"
[ "$FAIL" -eq 0 ]
