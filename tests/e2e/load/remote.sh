#!/usr/bin/env bash
# Load suite against a deployed gateway: the stress environment (infra/envs/stress), started by
# .github/workflows/stress.yml. Same synthetic dataset (gen-repo.py), helpers (lib.sh) and
# isolation oracle (cases.sh `visible_ok`) as tests/e2e/run-load.sh, but the gateway is the one
# on Railway, in front of a GitHub repository holding only that dataset, and identities sign in
# with ephemeral OIDC identities. No relay and no container here: what needs them (upstream operation
# counts, fault injection, restarts) stays in run-load.sh.
#
#   remote.sh seed   generates the dataset (LOAD_PROFILE), adds one commit binding deterministic
#                    OIDC identities (.org/users.yaml), and force-pushes it to the main
#                    branch of STRESS_REPO (reset at every run).
#   remote.sh run    scenarios R0..R5 below; measures in measures.tsv, summary in results.md.
#                    A scenario fails on a functional error (failed command, refused push, leak).
#                    Latencies are measured and reported, not enforced: the defects A..I of the
#                    Dec 11, 2026 stress test are still open (load/known-failures.tsv).
#
# Inputs: LOAD_PROFILE (small|large), STRESS_REPO (owner/name), STRESS_OIDC_ISSUER.
#   seed: STRESS_FIXTURE_TOKEN (read and write on STRESS_REPO only); STRESS_PUSH_URL overrides
#         the push destination (the dry run pushes to a local bare repository).
#   run:  STRESS_GATEWAY_URL, STRESS_OIDC_PRIVATE_KEY, STRESS_OIDC_KID,
#         STRESS_LEVELS (concurrent readers per step, default "5 20 50"),
#         STRESS_RUN_INFO (free text recorded in results.md: commit, image, sizing).
# Credentials only ever reach git through the environment (GIT_CONFIG_*), never its arguments.
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/lib.sh"
# shellcheck disable=SC1091
. "$HERE/cases.sh"

: "${STRESS_REPO:?}" "${STRESS_OIDC_ISSUER:?}"
mask() { [ -n "${GITHUB_ACTIONS:-}" ] && echo "::add-mask::$1"; return 0; }

seed() {
  : "${STRESS_FIXTURE_TOKEN:?}"
  local fx="$WORK/fixture.git" users blob tree commit
  dataset_build || return 1
  rm -rf "$fx" "$WORK/fixture.index"
  git init -q --bare -b main "$fx"
  git -C "$fx" fetch -q "$DATA/seed.bundle" main:main || return 1
  users="$(
    {
      printf 'version: 2\nusers:\n'
      printf '  admin:\n    admin: true\n    iss: %s\n    sub: user_admin\n    email: admin@stress.gitfacet.test\n' "$STRESS_OIDC_ISSUER"
      for id in $GEN_IDENTITIES wide; do
        printf '  %s:\n    iss: %s\n    sub: user_%s\n    email: %s@stress.gitfacet.test\n' \
          "$id" "$STRESS_OIDC_ISSUER" "$id" "$id"
      done
    }
  )" || return 1
  blob="$(printf '%s\n' "$users" | git -C "$fx" hash-object -w --stdin)"
  tree="$(export GIT_DIR="$fx" GIT_INDEX_FILE="$WORK/fixture.index"
    git read-tree main && git update-index --add --cacheinfo "100644,$blob,.org/users.yaml" && git write-tree)" || return 1
  commit="$(GIT_AUTHOR_NAME=Generator GIT_AUTHOR_EMAIL=generator@example.test \
    GIT_COMMITTER_NAME=Generator GIT_COMMITTER_EMAIL=generator@example.test \
    git -C "$fx" commit-tree "$tree" -p main -m "stress: bind identities to the gitfacet-stress test accounts")" || return 1
  git -C "$fx" update-ref refs/heads/main "$commit"
  echo "Pushing the $PROFILE dataset ($((GEN_BUNDLE_BYTES >> 20)) MiB bundle) to $STRESS_REPO…"
  (
    auth="$(printf 'x-access-token:%s' "$STRESS_FIXTURE_TOKEN" | base64 | tr -d '\r\n')"
    mask "$auth"
    # shellcheck disable=SC2030 # scoped to this push on purpose
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.https://github.com/.extraHeader \
      GIT_CONFIG_VALUE_0="Authorization: Basic $auth"
    git -C "$fx" push -q --force "${STRESS_PUSH_URL:-https://github.com/$STRESS_REPO.git}" main:main
  )
}

# ---------------------------------------------------------------------------------------------
# Identities: one Basic credential per identity (name : OIDC JWT, valid 1 h), minted again at the
# start of every scenario; files in a mode 700 directory.
# ---------------------------------------------------------------------------------------------
TOKENS="$WORK/tokens"
mint_tokens() {
  local id jwt
  mkdir -p "$TOKENS" && chmod 700 "$TOKENS"
  for id in admin $GEN_IDENTITIES wide; do
    jwt="$(sign_jwt "$id")" || return 1
    printf '%s:%s' "$id" "$jwt" | base64 | tr -d '\r\n' >"$TOKENS/$id"
    mask "$(cat "$TOKENS/$id")"
  done
}
sign_jwt() {
  local id="$1" now header payload signing signature
  now="$(date +%s)"
  header="$(printf '%s' '{"alg":"RS256","typ":"JWT","kid":"'"$STRESS_OIDC_KID"'"}' | base64 | tr '+/' '-_' | tr -d '=\r\n')"
  payload="$(python3 - "$STRESS_OIDC_ISSUER" "$STRESS_GATEWAY_URL" "$id" "$now" <<'PY'
import base64, json, sys
iss, aud, ident, now = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
claims = {"iss": iss, "aud": aud, "sub": "user_" + ident, "email": ident + "@stress.gitfacet.test",
          "email_verified": True, "iat": now, "exp": now + 3600}
raw = json.dumps(claims, separators=(",", ":")).encode()
print(base64.urlsafe_b64encode(raw).decode().rstrip("="))
PY
)"
  signing="$header.$payload"
  signature="$(printf '%s' "$signing" | openssl dgst -sha256 -sign "$STRESS_OIDC_PRIVATE_KEY" | base64 | tr '+/' '-_' | tr -d '=\r\n')" || return 1
  printf '%s.%s' "$signing" "$signature"
}
# gx <identity> <git args…>: overrides lib.sh's (dev identities) with the identity's OIDC token.
gx() {
  local user="$1" auth; shift
  auth="$(cat "$TOKENS/$user")"
  (
    # shellcheck disable=SC2031 # scoped to this command on purpose
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader GIT_CONFIG_VALUE_0="Authorization: Basic $auth"
    git -c credential.helper= -c http.lowSpeedLimit=1 -c http.lowSpeedTime=600 "$@"
  )
}
start_scenario() {
  REASONS=""
  rm -rf "$WORK/c/$SC"; mkdir -p "$WORK/c/$SC"
  mint_tokens || { fail_reason setup "could not mint the Git tokens"; return 1; }
}
ids_cycle() { # ids_cycle <n>: n identities, cycling over u01..uNN
  local i=0 ids
  read -r -a ids <<<"$GEN_IDENTITIES"
  while [ "$i" -lt "$1" ]; do echo "${ids[$((i % ${#ids[@]}))]}"; i=$((i + 1)); done
}

# R0 — First read after deployment, then a full clone of one identity's view. Not a cold start:
# Railway's health check already called /ready, which made josh fetch the repository and the
# gateway read the rules at the tip. The cold start (restart, then first read) is N1 in
# run-load.sh.
rs_R0() {
  start_scenario || return
  local r="$WORK/c/$SC/first"
  timed "$r" gx admin ls-remote "$URL"
  measure first_read_after_deploy_seconds "$(res_secs "$r")" s
  [ "$(res_rc "$r")" = 0 ] || { fail_reason read-failed "first read failed" "$(cat "$r.out")"; return; }
  timed "$WORK/c/$SC/clone" work_clone u01 r0
  measure view_clone_seconds "$(res_secs "$WORK/c/$SC/clone")" s
  [ "$(res_rc "$WORK/c/$SC/clone")" = 0 ] || fail_reason read-failed "clone of u01's view failed"
}

# R1 — Fixed cost of a no-op command (A1): 3 ls-remote and 3 fetch. Requirement: p95 < 2 s in
# front of GitHub (Dec 11: 2.06 s).
rs_R1() {
  start_scenario || return
  local i r times="" fails=0
  work_clone u01 clone || { fail_reason setup "clone failed"; return; }
  for i in 1 2 3 4 5 6; do
    r="$WORK/c/$SC/r$i"
    if [ "$i" -le 3 ]; then timed "$r" gx u01 ls-remote "$URL"; else timed "$r" gx u01 -C "$(D clone)" fetch -q origin; fi
    [ "$(res_rc "$r")" = 0 ] || fails=$((fails + 1))
    times="$times $(res_secs "$r")"
  done
  # shellcheck disable=SC2086 # list of values
  { measure noop_seconds_p50 "$(stat_of p50 $times)" s; measure noop_seconds_max "$(stat_of max $times)" s; }
  [ "$fails" -eq 0 ] || fail_reason read-failed "$fails of 6 no-op commands failed"
}

# R2 — Concurrent no-op reads (B1, and I1 at the higher levels): STRESS_LEVELS simultaneous
# clients. Requirement: 20 simultaneous reads within 3x a single read (Dec 11: 31 commands per
# minute at every level, p95 183 s with 100 clients).
rs_R2() {
  start_scenario || return
  local n i u r t0 wall times fails
  for u in $(ids_cycle "$(echo "$GEN_IDENTITIES" | wc -w)"); do gx "$u" ls-remote "$URL" >/dev/null 2>&1; done
  for n in ${STRESS_LEVELS:-5 20 50}; do
    t0="$(now)"; i=0
    for u in $(ids_cycle "$n"); do
      i=$((i + 1))
      timed "$WORK/c/$SC/l$n-$i" gx "$u" ls-remote "$URL" &
    done
    wait
    wall="$(since "$t0")"; times=""; fails=0
    for i in $(seq 1 "$n"); do
      r="$WORK/c/$SC/l$n-$i"
      times="$times $(res_secs "$r")"
      [ "$(res_rc "$r")" = 0 ] || fails=$((fails + 1))
    done
    measure "clients_${n}_wall_seconds" "$wall" s
    # shellcheck disable=SC2086 # list of values
    measure "clients_${n}_read_seconds_p95" "$(stat_of p95 $times)" s
    measure "clients_${n}_commands_per_minute" "$(calc "$n * 60 / $wall")"
    measure "clients_${n}_failed" "$fails"
    [ "$fails" -eq 0 ] || fail_reason read-failed "$fails of $n concurrent reads failed" "$(cat "$WORK/c/$SC/l$n-"*.out | sort | uniq -c | head -5)"
  done
}

# R3 — Cost of a small push on a big repository (C1). Requirement: p95 < 15 s in front of GitHub
# (Dec 11: 80-130 s).
rs_R3() {
  start_scenario || return
  local folder r
  folder="$(first_owned u01)"
  work_clone u01 r3 || { fail_reason setup "clone failed"; return; }
  small_commit r3 "$folder" "r3-push-$$" 1024
  r="$WORK/c/$SC/push"
  timed "$r" gx u01 -C "$(D r3)" push -q origin HEAD:main
  measure push_seconds "$(res_secs "$r")" s
  [ "$(res_rc "$r")" = 0 ] || fail_reason push-refused "1 KiB push refused" "$(cat "$r.out")"
}

# R4 — Isolation under concurrent reads and pushes (J1): 3 pushers, 6 readers and `wide` for
# 30 s, then every reader's clone holds its own view only.
rs_R4() {
  start_scenario || return
  local u k end landed=0 pushers="u01 u02 u03" readers="u05 u06 u07 u08 u09 u10"
  for u in $pushers $readers wide; do work_clone "$u" "j1-$u" || { fail_reason setup "clone $u failed"; return; }; done
  end="$(perl -e 'print time + 30')"
  for u in $pushers; do
    ( f="$(first_owned "$u")"
      for k in 1 2; do
        small_commit "j1-$u" "$f" "j1-$f-$k" 256
        for _try in 1 2 3 4 5 6; do
          gx "$u" -C "$(D "j1-$u")" push -q origin HEAD:main >/dev/null 2>&1 && { touch "$WORK/c/$SC/landed-$u-$k"; break; }
          gx "$u" -C "$(D "j1-$u")" pull -q --rebase origin main >/dev/null 2>&1
          sleep 1
        done
      done ) &
  done
  for u in $readers wide; do
    ( while [ "$(perl -e 'print time')" -lt "$end" ]; do
        gx "$u" -C "$(D "j1-$u")" fetch -q origin >/dev/null 2>&1
        sleep 1
      done ) &
  done
  wait
  for u in $readers wide; do visible_ok "$u" "$(D "j1-$u")" "after load"; done
  for k in "$WORK/c/$SC"/landed-*; do [ -e "$k" ] && landed=$((landed + 1)); done
  measure commits_landed "$landed"
  [ "$landed" -ge 1 ] || fail_reason push-refused "no push landed during the isolation run"
}

# R5 — Propagation of an accepted commit (K1). Requirement: within 10 s in front of GitHub
# (Dec 11: 3.3-6.0 s).
rs_R5() {
  start_scenario || return
  local folder tok t0 seen="" i
  folder="$(first_owned u01)"; tok="r5-$$"
  if ! work_clone u01 r5a || ! work_clone u02 r5b; then fail_reason setup "clone failed"; return; fi
  small_commit r5a "$folder" "$tok" 256
  gx u01 -C "$(D r5a)" push -q origin HEAD:main >"$WORK/c/$SC/push.out" 2>&1 \
    || { fail_reason push-refused "push refused" "$(cat "$WORK/c/$SC/push.out")"; return; }
  t0="$(now)"
  for i in $(seq 1 30); do
    gx u02 -C "$(D r5b)" fetch -q origin >/dev/null 2>&1
    if git -C "$(D r5b)" log --format=%s origin/main | grep -- "$tok" >/dev/null; then seen="$(since "$t0")"; break; fi
  done
  measure propagation_seconds "${seen:-never}" s
  [ -n "$seen" ] || fail_reason propagation-missing "the commit never reached the other reader"
}

run() {
  : "${STRESS_GATEWAY_URL:?}" "${STRESS_OIDC_PRIVATE_KEY:?}" "${STRESS_OIDC_KID:?}"
  # shellcheck disable=SC1091
  . "$DATA/profile.env" || { echo "run seed first (no dataset in $DATA)" >&2; return 1; }
  GW="${STRESS_GATEWAY_URL%/}"
  URL="$GW/$STRESS_REPO.git"
  : >"$WORK/measures.tsv"
  local results="" bad=0 outcome secs t0 t_all
  t_all="$(now)"
  for SC in R0 R1 R2 R3 R4 R5; do
    echo "== $SC"
    t0="$(now)"
    "rs_$SC"
    secs="$(since "$t0")"
    if [ -z "$REASONS" ]; then outcome=PASS; else outcome=FAIL; bad=$((bad + 1)); fi
    echo "   -> $outcome ($secs s)${REASONS:+ reasons: $REASONS}"
    results="$results$SC	$outcome	${REASONS:--}	$secs
"
  done
  {
    echo "Gateway: $GW; repository: $STRESS_REPO; profile: $PROFILE ($GEN_TOTAL_FILES files," \
      "bundle $((GEN_BUNDLE_BYTES >> 20)) MiB); ${STRESS_RUN_INFO:-}"
    echo
    echo "| Scenario | Outcome | Reasons | Seconds |"
    echo "|---|---|---|---|"
    printf '%s' "$results" | awk -F'\t' 'NF {printf "| %s | %s | %s | %s |\n", $1, $2, $3, $4}'
    echo
    echo "| Scenario | Measure | Value | Unit |"
    echo "|---|---|---|---|"
    awk -F'\t' 'NF {printf "| %s | %s | %s | %s |\n", $1, $2, $3, $4}' "$WORK/measures.tsv"
  } >"$WORK/results.md"
  echo "Stress suite ($PROFILE, $(since "$t_all") s): $bad scenario(s) FAIL; summary: $WORK/results.md"
  [ -n "${GITHUB_STEP_SUMMARY:-}" ] && { echo "### Stress suite ($PROFILE)"; echo; cat "$WORK/results.md"; } >>"$GITHUB_STEP_SUMMARY"
  [ "$bad" -eq 0 ]
}

mkdir -p "$WORK"
case "${1:-}" in
  seed) seed ;;
  run) run ;;
  *) echo "usage: remote.sh <seed|run>" >&2; exit 64 ;;
esac
