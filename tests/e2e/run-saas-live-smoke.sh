#!/usr/bin/env bash
# Live smoke check of the SaaS gateway (batch B, #15): replays M01, M02, and M03 from the
# hermetic harness (tests/e2e/run-multitenant-e2e.sh) against a deployed instance, with real
# identity tokens and private repos gitfacet/e2e-tenant-a and gitfacet/e2e-tenant-b.
#
# Variables (all three required, otherwise SKIP and exit 0):
#   GITFACET_LIVE_URL       gateway URL, e.g. https://git-staging.gitfacet.com
#   GITFACET_LIVE_TOKEN_A   identity token for a member of org A only
#   GITFACET_LIVE_TOKEN_B   identity token for a member of org B only
# Optional:
#   GITFACET_LIVE_REPO_A    default gitfacet/e2e-tenant-a
#   GITFACET_LIVE_REPO_B    default gitfacet/e2e-tenant-b
#   GITFACET_LIVE_LOGIN_A, GITFACET_LIVE_LOGIN_B
#                           Basic username (default gfct, ignored by OIDC gateway; used to
#                           replay this script against the identity-dev harness where it is
#                           the identity: user_alice, user_bob)
#
# Tokens are never passed on a command line or in a URL: they are written to private netrc
# files (mode 0600) in a temporary directory, read by curl (--netrc-file) and git (per-user
# HOME), and deleted on exit.
set -u -o pipefail

if [ -z "${GITFACET_LIVE_URL:-}" ] || [ -z "${GITFACET_LIVE_TOKEN_A:-}" ] \
  || [ -z "${GITFACET_LIVE_TOKEN_B:-}" ]; then
  echo "SKIP: GITFACET_LIVE_URL, GITFACET_LIVE_TOKEN_A, and GITFACET_LIVE_TOKEN_B required for live smoke"
  exit 0
fi

for bin in git curl python3; do
  command -v "$bin" >/dev/null 2>&1 || { echo "live smoke: $bin not found" >&2; exit 1; }
done

BASE="${GITFACET_LIVE_URL%/}"
REPO_A="${GITFACET_LIVE_REPO_A:-gitfacet/e2e-tenant-a}"
REPO_B="${GITFACET_LIVE_REPO_B:-gitfacet/e2e-tenant-b}"
MISSING="gitfacet/does-not-exist-$(python3 -c 'import secrets; print(secrets.token_hex(6))')"
case "$BASE" in
  https://*) ;;
  http://127.0.0.1* | http://localhost*) ;;
  *) echo "live smoke: GITFACET_LIVE_URL must use https" >&2; exit 1 ;;
esac
HOST="$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.urlsplit(sys.argv[1]).hostname)' "$BASE")"

umask 077
TMP="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-live.XXXXXX")"

trap 'rm -rf "$TMP"' EXIT

# netrc <user> <login> <token>: home directory for the user with their .netrc.
# Token is used as the Basic password.
netrc() {
  mkdir -p "$TMP/$1"
  printf 'machine %s\nlogin %s\npassword %s\n' "$HOST" "$2" "$3" >"$TMP/$1/.netrc"
  chmod 0600 "$TMP/$1/.netrc"
}
netrc a "${GITFACET_LIVE_LOGIN_A:-gfct}" "$GITFACET_LIVE_TOKEN_A"
netrc b "${GITFACET_LIVE_LOGIN_B:-gfct}" "$GITFACET_LIVE_TOKEN_B"
mkdir -p "$TMP/anon"
: >"$TMP/anon/.netrc"

export GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false SSH_ASKPASS=/bin/false
export GIT_CONFIG_GLOBAL="$TMP/gitconfig"
printf '[init]\n\tdefaultBranch = main\n[credential]\n\thelper =\n' >"$GIT_CONFIG_GLOBAL"

PASSED=""
FAILED=""
pass() { echo "  OK    $1: $2"; PASSED="$PASSED $1"; }
fail() { echo "  FAIL  $1: $2" >&2; FAILED="$FAILED $1"; }

# probe <out> <a|b|anon> <path>: HTTP code; stable headers (excluding date and hosting
# request IDs) and body written to <out>.head and <out>.body.
probe() {
  local out="$1" who="$2" path="$3" code
  code="$(curl -sS --netrc-file "$TMP/$who/.netrc" -m 30 -D "$out.raw" -o "$out.body" \
    -w '%{http_code}' "$BASE$path")"
  tr -d '\r' <"$out.raw" | grep -viE '^(date|x-railway-[a-z-]*|x-request-id|server-timing|via|cf-[a-z-]*|age|report-to|nel):' \
    | LC_ALL=C sort >"$out.head"
  echo "$code"
}
refs() { printf '/%s.git/info/refs?service=git-upload-pack' "$1"; }

echo "Live smoke check of $BASE"

# M01 — each user clones their organization's repo.
m01_ok=1
for pair in "a $REPO_A" "b $REPO_B"; do
  who="${pair%% *}" repo="${pair#* }"
  if HOME="$TMP/$who" git clone -q "$BASE/$repo.git" "$TMP/clone-$who" >"$TMP/clone-$who.log" 2>&1 \
    && [ -n "$(git -C "$TMP/clone-$who" rev-parse --verify -q HEAD)" ]; then
    echo "    $who -> $repo: $(git -C "$TMP/clone-$who" ls-files | wc -l | tr -d ' ') file(s)"
  else
    m01_ok=0
    echo "    $who -> $repo: failed" >&2
    tail -3 "$TMP/clone-$who.log" >&2
  fi
done
if [ "$m01_ok" = 1 ] && [ "$(git -C "$TMP/clone-a" rev-parse HEAD)" != "$(git -C "$TMP/clone-b" rev-parse HEAD)" ]; then
  pass M01 "A clones $REPO_A, B clones $REPO_B"
else
  fail M01 "clone failed or identical contents"
fi

# M02 — A requests B's repo, then a nonexistent repo: identical 404s.
c1="$(probe "$TMP/m02-b" a "$(refs "$REPO_B")")"
c2="$(probe "$TMP/m02-x" a "$(refs "$MISSING")")"
if [ "$c1" = 404 ] && [ "$c2" = 404 ] && cmp -s "$TMP/m02-b.head" "$TMP/m02-x.head" \
  && cmp -s "$TMP/m02-b.body" "$TMP/m02-x.body"; then
  pass M02 "identical 404s for B's repo and a nonexistent repo"
else
  fail M02 "codes $c1/$c2"
  diff "$TMP/m02-b.head" "$TMP/m02-x.head" >&2
fi

# M03 — without credentials: identical 401s.
c1="$(probe "$TMP/m03-a" anon "$(refs "$REPO_A")")"
c2="$(probe "$TMP/m03-x" anon "$(refs "$MISSING")")"
if [ "$c1" = 401 ] && [ "$c2" = 401 ] && cmp -s "$TMP/m03-a.head" "$TMP/m03-x.head" \
  && cmp -s "$TMP/m03-a.body" "$TMP/m03-x.body"; then
  pass M03 "identical 401s without credentials"
else
  fail M03 "codes $c1/$c2"
  diff "$TMP/m03-a.head" "$TMP/m03-x.head" >&2
fi

if [ -z "$FAILED" ]; then
  echo "Live smoke check: M01, M02, and M03 passed."
  exit 0
fi
echo "Live smoke check: failures:$FAILED" >&2
exit 1
