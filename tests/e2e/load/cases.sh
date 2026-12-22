# shellcheck shell=bash
# Load and robustness scenarios A1..N1 (tests/e2e/run-load.sh), loaded after load/lib.sh.
#
# Each scenario reproduces a defect found by the stress test of Dec 11, 2026 (A..I), locks in
# what held (J..N), or verifies the managed local-reference path (R2). It reports failures with `fail_reason <token>`: the token is what
# known-failures.tsv matches, so an expected failure only stays green while it fails for the
# expected reason. Requirements cited are in openspec/specs/load-robustness/spec.md.
#
# "GitHub-like latency" = GITHUB_LATENCY_MS (150 ms) per upstream HTTP request: with it, a no-op
# command costs 2.0 s and the instance serves 31 commands per minute, the values measured on the
# real instance.

# ---------------------------------------------------------------------------------------------
# A1 — Fixed cost of a no-op command.
# Defect A: the gateway calls facet-engine twice per command (`current_head` in
# server/crates/gateway/src/proxy.rs, then the pinned request) and facet-engine contacts the upstream twice
# per call, without cache (dist/entrypoint.sh starts facet-engine without upstream caching).
# Dec 11: ls-remote 2.06 s (p95 2.16 s) and no-op fetch 2.22 s, against 0.7 s directly on GitHub.
# Requirement "No-op command cost": at most one upstream Git operation per command; p95 < 2 s in
# front of GitHub, i.e. < 1.0 s here (3 HTTP round trips at 150 ms plus local work).
ld_A1() {
  setup_test aio || return
  local me=u01 i r ops maxops=0 times="" t
  work_clone "$me" a1 || { fail_reason setup "clone failed"; return; }
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  for i in 1 2 3 4 5 6; do
    relay_reset upstream
    r="$WORK/c/$SC/r$i"
    if [ $i -le 3 ]; then timed "$r" gx "$me" ls-remote "$URL"; else timed "$r" gx "$me" -C "$(D a1)" fetch -q origin; fi
    [ "$(res_rc "$r")" = 0 ] || fail_reason read-failed "no-op command $i failed" "$(cat "$r.out")"
    ops="$(m upstream ops)"; t="$(res_secs "$r")"
    note "command $i: ${t}s, $ops upstream operations, $(m upstream requests) upstream HTTP requests"
    [ "$ops" -gt "$maxops" ] && maxops="$ops"
    times="$times $t"
  done
  measure noop_upstream_operations_max "$maxops"
  measure noop_seconds_p50 "$(stat_of p50 $times)" s
  measure noop_seconds_max "$(stat_of max $times)" s
  [ "$maxops" -le 1 ] || fail_reason upstream-ops-per-noop "$maxops upstream Git operations for one no-op command (limit 1)"
  fcmp "$(stat_of p50 $times)" le 1.0 \
    || fail_reason noop-latency "no-op command p50 $(stat_of p50 $times)s with ${GITHUB_LATENCY_MS} ms upstream latency (limit 1.0 s)"
}

# ---------------------------------------------------------------------------------------------
# B1 — Reads served one at a time.
# Defect B: FacetEngine contacts the upstream one request at a time (single queue) and nothing is
# cached, so the instance serves a fixed number of commands per minute whatever the number of
# clients.
# Dec 11: 31 commands/min at every level; read p95 9.8 s with 5 clients, 19.6 s with 10, 183 s
# with 100 (GitHub direct: ~1 s at every level).
# Requirement "Concurrent reads": 20 simultaneous no-op reads finish within 3x a single read, and
# the upstream work does not grow with the number of clients when the head has not changed.
ld_B1() {
  setup_test aio || return
  local n=20 i u r t0 wall ops times="" fails=0
  local single=()
  # Warm every identity's view without latency (first reads compute views).
  for i in $(seq 1 "$n"); do gx "$(printf 'u%02d' "$i")" ls-remote "$URL" >/dev/null 2>&1; done
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  for i in 1 2 3; do
    timed "$WORK/c/$SC/single$i" gx u01 ls-remote "$URL"
    single+=("$(res_secs "$WORK/c/$SC/single$i")")
  done
  relay_reset upstream
  t0="$(now)"
  for i in $(seq 1 "$n"); do
    u="$(printf 'u%02d' "$i")"
    timed "$WORK/c/$SC/burst$i" gx "$u" ls-remote "$URL" &
  done
  wait
  wall="$(since "$t0")"
  for i in $(seq 1 "$n"); do
    r="$WORK/c/$SC/burst$i"
    times="$times $(res_secs "$r")"
    [ "$(res_rc "$r")" = 0 ] || fails=$((fails + 1))
  done
  ops="$(m upstream ops)"
  measure single_read_seconds_p50 "$(stat_of p50 "${single[@]}")" s
  measure burst_wall_seconds "$wall" s
  measure burst_read_seconds_p95 "$(stat_of p95 $times)" s
  measure burst_upstream_operations "$ops"
  measure upstream_max_in_flight "$(m upstream max-in-flight)"
  measure commands_per_minute "$(calc "$n * 60 / $wall")"
  [ "$fails" -eq 0 ] || fail_reason read-failed "$fails of $n concurrent reads failed"
  # Twenty concurrent git ls-remote forks share fixed startup and TLS jitter on busy CI
  # runners, while twenty serialized reads take roughly 20 * p50. Keep the fixed overhead
  # margin comfortably above that jitter without weakening the serialized-read signal.
  local limit; limit="$(calc "3 * $(stat_of p50 "${single[@]}") + 1.5")"
  fcmp "$wall" le "$limit" \
    || fail_reason reads-serialized "$n concurrent no-op reads took ${wall}s, single read $(stat_of p50 "${single[@]}")s (limit ${limit}s)"
  [ "$ops" -le 2 ] \
    || fail_reason upstream-ops-scale-with-clients "$ops upstream Git operations for $n no-op reads of an unchanged head (limit 2)"
}

# ---------------------------------------------------------------------------------------------
# C1 — Cost of a small push on a big repository.
# Defect C: `run_push` (server/crates/gateway/src/push.rs) fetches the author's whole view, then
# the full upstream tree (`fetch --depth=1` of the unfiltered view, step 9) and lists every path
# (`all_paths_at`), whatever the size of the commit.
# Dec 11: a one-commit push took 80-130 s and 3-4 GB of memory on a 1.3 GiB repository,
# whatever the author's view (0.3 MiB to 1 GiB).
# Requirement "Push cost": what the gateway reads from facet-engine/upstream for a push is bounded by the
# author's view and the pushed data, not by the repository; push p95 < 15 s in front of GitHub.
# Composed mode: the facet-engine relay counts what the gateway reads from FacetEngine.
ld_C1() {
  setup_test composed || return
  local me=u01 folder view bytes up bound r mem
  folder="$(first_owned "$me")"
  relay_reset facet-engine
  work_clone "$me" c1 || { fail_reason setup "clone failed"; return; }
  view="$(m facet-engine bytes)"
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  small_commit c1 "$folder" "c1-push-$$" 1024
  relay_reset facet-engine; relay_reset upstream
  mem_sampler_start
  r="$WORK/c/$SC/push"
  timed "$r" gx "$me" -C "$(D c1)" push -q origin HEAD:main
  mem="$(mem_sampler_stop)"
  bytes="$(m facet-engine bytes)"; up="$(m upstream bytes)"
  bound=$((2 * view + 4 * 1048576))
  measure author_view_clone_bytes "$view" B
  measure push_bytes_from_facet_engine "$bytes" B
  measure push_bytes_from_upstream "$up" B
  measure repository_bundle_bytes "$GEN_BUNDLE_BYTES" B
  measure push_seconds "$(res_secs "$r")" s
  measure push_peak_memory "$mem" MiB
  measure push_facet_engine_requests "$(m facet-engine requests)"
  [ "$(res_rc "$r")" = 0 ] || { fail_reason push-refused "1 KiB push refused" "$(cat "$r.out")"; return; }
  [ "$bytes" -le "$bound" ] \
    || fail_reason push-bytes "1 KiB push read $bytes bytes from facet-engine (author's view $view bytes; limit $bound = 2 x view + 4 MiB)"
  fcmp "$(res_secs "$r")" le 15 \
    || fail_reason push-slow "1 KiB push took $(res_secs "$r")s with ${GITHUB_LATENCY_MS} ms upstream latency (limit 15 s)"
  if [ "$PROFILE" = large ] && [ "$mem" -gt 4096 ]; then
    fail_reason push-memory "peak memory ${mem} MiB during a 1 KiB push (limit 4096 MiB)"
  fi
}

# ---------------------------------------------------------------------------------------------
# D1 — Saturation by pushes.
# Defect D: `receive` (push.rs) reads the head and the rules (facet-engine, upstream) BEFORE taking the
# non-blocking push permit, so each "too many pushes" refusal queues behind the reads; `/ready`
# (proxy.rs) goes through the same facet-engine queue.
# Dec 11, peak at 5 pushes/min: 1 push accepted out of 50 in 10 min, refusals taking 4 to 46 s,
# reads 15-90 s, `/ready` silent for 6.5 min.
# Requirement "Push saturation": while pushes are saturated, `/ready` answers in < 1 s, a push
# over the limit is refused in < 1 s with 503 and Retry-After, reads stay within budget (3 s here).
ld_D1() {
  setup_test aio GITACL_MAX_CONCURRENT_PUSHES=1 || return
  local me=u01 folder i j u r codes slow=0 noretry=0 bad=0 probes=0 maxref="" rmax rtimes="" ready_bad
  folder="$(first_owned "$me")"
  work_clone "$me" d1 || { fail_reason setup "clone failed"; return; }
  small_commit d1 "$folder" "d1-holder-$$" 512
  for i in $(seq 2 10); do gx "$(printf 'u%02d' "$i")" ls-remote "$URL" >/dev/null 2>&1; done
  # The holder's write reaches the upstream, whose answer is held for 30 s: the only push permit
  # stays taken.
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS,\"hold_receive_pack_s\":30,\"fault_count\":1}"
  timed "$WORK/c/$SC/holder" gx "$me" -C "$(D d1)" push -q origin HEAD:main &
  local holder=$!
  for i in $(seq 1 120); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.5; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "holder push never reached the upstream write"; wait "$holder"; return; }
  # Saturation window: 8 identities try to push (refusal expected), /ready probed, one reader.
  ready_probe 15 0.5 "$WORK/c/$SC/ready" &
  local rp=$!
  # A push request (one ref update command, then flush), not Git's 4-byte `0000` pre-flight
  # request: the pre-flight only checks access and takes no permit (#81), so it is not refused.
  local cmd
  cmd="$(printf '%040d %s refs/heads/d1-probe' 0 "$(printf '1%.0s' $(seq 40))")"
  printf '%04x%s\0report-status\n0000' $((${#cmd} + 4 + 15)) "$cmd" >"$WORK/c/$SC/flush.req"
  for i in $(seq 2 9); do
    u="$(printf 'u%02d' "$i")"
    ( for j in 1 2 3; do
        curl -s -o /dev/null -D "$WORK/c/$SC/p$i-$j.h" -m 60 -w '%{http_code} %{time_total}\n' \
          -H "Authorization: Basic $(basic_of "$u")" -H "Content-Type: application/x-git-receive-pack-request" \
          --data-binary "@$WORK/c/$SC/flush.req" "$URL/git-receive-pack" >"$WORK/c/$SC/p$i-$j" 2>/dev/null \
          || echo "000 60" >"$WORK/c/$SC/p$i-$j"
        sleep 1
      done ) &
  done
  for j in 1 2 3; do
    timed "$WORK/c/$SC/read$j" gx u10 ls-remote "$URL"
    rtimes="$rtimes $(res_secs "$WORK/c/$SC/read$j")"
    sleep 1
  done
  wait $rp
  for i in $(seq 2 9); do for j in 1 2 3; do
    r="$WORK/c/$SC/p$i-$j"
    while [ ! -s "$r" ]; do sleep 0.5; done
    probes=$((probes + 1))
    # shellcheck disable=SC2046 # "<status> <seconds>"
    set -- $(cat "$r")
    maxref="$maxref $2"
    [ "$1" = 503 ] || bad=$((bad + 1))
    fcmp "$2" lt 1.0 || slow=$((slow + 1))
    grep -qi '^retry-after:' "$r.h" || noretry=$((noretry + 1))
  done; done
  wait "$holder"
  # shellcheck disable=SC2046 # one value per sample
  rmax="$(stat_of max $(awk '{print $2}' "$WORK/c/$SC/ready"))"
  ready_bad="$(awk '$1 != 200' "$WORK/c/$SC/ready" | wc -l | tr -d ' ')"
  measure ready_seconds_max "$rmax" s
  measure ready_non_200 "$ready_bad"
  measure refusal_seconds_p50 "$(stat_of p50 $maxref)" s
  measure refusal_seconds_max "$(stat_of max $maxref)" s
  measure refusals_not_503 "$bad"
  measure read_seconds_max "$(stat_of max $rtimes)" s
  measure holder_push_rc "$(res_rc "$WORK/c/$SC/holder")"
  fcmp "$rmax" lt 1.0 && [ "$ready_bad" -eq 0 ] \
    || fail_reason ready-slow "/ready took up to ${rmax}s ($ready_bad non-200) while pushes were saturated (limit 1 s)"
  [ "$slow" -eq 0 ] \
    || fail_reason refusal-slow "$slow of $probes over-limit pushes answered in >= 1 s (max $(stat_of max $maxref)s)"
  [ "$bad" -eq 0 ] && [ "$noretry" -eq 0 ] \
    || fail_reason refusal-not-explicit "$bad of $probes over-limit pushes not answered 503, $noretry without Retry-After"
  fcmp "$(stat_of max $rtimes)" le 3.0 \
    || fail_reason reads-slow-under-push-load "reads took up to $(stat_of max $rtimes)s during push saturation (limit 3 s)"
  [ "$(res_rc "$WORK/c/$SC/holder")" = 0 ] \
    || fail_reason holder-push-failed "the push holding the permit failed" "$(cat "$WORK/c/$SC/holder.out")"
}

# ---------------------------------------------------------------------------------------------
# E1 — Two simultaneous pushes in different folders.
# Defect E: each push is replayed onto the head read at its start; when another push lands
# meanwhile, the upstream refuses the write at the very end ("main changed during the push").
# Dec 11, real rate 0.5 push/min: 3 of 8 attempts failed that way, after ~100 s of work each.
# Requirement "Concurrent pushes on separate folders" (NEW, product decision): two pushes by
# different identities on folders that do not overlap are both accepted.
ld_E1() {
  setup_test aio || return
  # u01 and u03 own mutually invisible folders. Their independent writes must both be
  # accepted after the gateway replays each commit onto the checked upstream head.
  local a=u01 b=u03 fa fb ra rb
  fa="$(first_owned "$a")"; fb="$(first_owned "$b")"
  work_clone "$a" e1a && work_clone "$b" e1b || { fail_reason setup "clone failed"; return; }
  small_commit e1a "$fa" "e1-a-$$" 1024
  small_commit e1b "$fb" "e1-b-$$" 1024
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  ra="$WORK/c/$SC/pa"; rb="$WORK/c/$SC/pb"
  timed "$ra" gx "$a" -C "$(D e1a)" push origin HEAD:main &
  timed "$rb" gx "$b" -C "$(D e1b)" push origin HEAD:main &
  wait
  measure push_a_seconds "$(res_secs "$ra")" s
  measure push_b_seconds "$(res_secs "$rb")" s
  measure push_a_rc "$(res_rc "$ra")"
  measure push_b_rc "$(res_rc "$rb")"
  local f
  for f in "$ra" "$rb"; do
    if [ "$(res_rc "$f")" != 0 ]; then
      if grep -q "main changed during the push" "$f.out"; then
        fail_reason concurrent-push-refused "push on a separate folder refused after $(res_secs "$f")s: main changed during the push" "$(grep -i 'git-acl' "$f.out")"
      else
        fail_reason push-refused "push refused for another reason" "$(cat "$f.out")"
      fi
    fi
  done
  if [ "$(res_rc "$ra")" = 0 ] && [ "$(res_rc "$rb")" = 0 ]; then
    up_has_token "e1-a-$$" && up_has_token "e1-b-$$" \
      || fail_reason accepted-but-missing "both pushes accepted but a commit is missing upstream"
  fi
}

# ---------------------------------------------------------------------------------------------
# E2..E5 — View-tip and upstream-race checks for the local reference repository.
ld_E2() {
  setup_test aio || return
  local a=u01 b=u02 fa fb ra rb first second tok="e2-$$" delta
  fa="$(first_owned "$a")"; fb="$(first_owned "$b")"
  work_clone "$a" e2a && work_clone "$b" e2b || { fail_reason setup "clone failed"; return; }
  small_commit e2a "$fa" "$tok-a" 256; small_commit e2b "$fb" "$tok-b" 256
  ra="$WORK/c/$SC/a"; rb="$WORK/c/$SC/b"
  relay_config upstream '{"hold_receive_pack_s":2,"fault_count":1}'
  timed "$ra" gx "$a" -C "$(D e2a)" push origin HEAD:main &
  local p1=$!
  for _ in $(seq 1 60); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.1; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "first write did not reach relay"; wait "$p1"; return; }
  timed "$rb" gx "$b" -C "$(D e2b)" push origin HEAD:main
  wait "$p1"
  [ "$(res_rc "$ra")" = 0 ] || { fail_reason push-refused "first push failed"; return; }
  [ "$(res_rc "$rb")" != 0 ] || { fail_reason missing-fetch-first "second push unexpectedly accepted"; return; }
  grep -q "fetch first" "$rb.out" && grep -qi "fast-forward" "$rb.out" \
    || fail_reason wrong-refusal "second push did not report fetch first and fast-forward"
  delta="$(awk 'NR==1{a=$4} NR==2{d=$4-a; if (d<0)d=-d; print d}' "$ra" "$rb")"
  fcmp "$delta" le 2.0 || fail_reason queued-too-slow "second response was ${delta}s after first"
  gx "$b" -C "$(D e2b)" pull --rebase -q origin main >/dev/null \
    || { fail_reason rebase-failed "pull --rebase failed"; return; }
  timed "$WORK/c/$SC/retry" gx "$b" -C "$(D e2b)" push origin HEAD:main
  [ "$(res_rc "$WORK/c/$SC/retry")" = 0 ] || fail_reason retry-refused "rebased second push failed"
  up_has_token "$tok-a" && up_has_token "$tok-b" || fail_reason accepted-but-missing "both commits missing upstream"
}

ld_E3() {
  setup_test aio || return
  local me=u01 folder tok="e3-$$" holder i hidden before after
  folder="$(first_owned "$me")"; hidden="$(visible_to wide | grep -v "^$folder$" | sed -n '1p')"
  work_clone "$me" e3 || { fail_reason setup "clone failed"; return; }
  small_commit e3 "$folder" "$tok" 256
  relay_config upstream '{"delay_before_receive_pack_s":12,"fault_count":1}'
  timed "$WORK/c/$SC/first" gx "$me" -C "$(D e3)" push origin HEAD:main & holder=$!
  for i in $(seq 1 60); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.2; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "write hold not reached"; wait "$holder"; return; }
  up_change "e3-direct" "echo e3 >'$hidden/e3-direct.txt'" \
    || { fail_reason setup "direct upstream write failed"; wait "$holder"; return; }
  wait "$holder"
  grep -q "fetch first" "$WORK/c/$SC/first.out" || fail_reason wrong-refusal "delayed push did not report fetch first"
  ! up_has_token "$tok" || fail_reason wrote-stale-commit "stale push wrote upstream"
  up_has_token e3-direct || fail_reason direct-write-missing "direct upstream write missing"
  before="$(gx "$me" -C "$(D e3)" rev-parse origin/main)"
  gx "$me" -C "$(D e3)" pull --rebase -q origin main >/dev/null \
    || { fail_reason pull-failed "pull --rebase failed"; return; }
  after="$(gx "$me" -C "$(D e3)" rev-parse origin/main)"
  [ "$before" = "$after" ] || fail_reason unexpected-pull "pull brought an unexpected commit"
  timed "$WORK/c/$SC/retry" gx "$me" -C "$(D e3)" push origin HEAD:main
  [ "$(res_rc "$WORK/c/$SC/retry")" = 0 ] || fail_reason retry-refused "second push after pull --rebase failed"
  up_has_token "$tok" && up_has_token e3-direct || fail_reason accepted-but-missing "retry/direct commits missing"
}

ld_E4() {
  setup_test aio || return
  local me=u01 folder="$(first_owned u01)" tok="e4-$$" before after
  work_clone "$me" e4 || { fail_reason setup "clone failed"; return; }
  small_commit e4 "$folder" "$tok" 256
  before="$(m upstream requests receive-pack)"; timed "$WORK/c/$SC/push" gx "$me" -C "$(D e4)" push origin HEAD:main
  after="$(m upstream requests receive-pack)"
  [ "$(res_rc "$WORK/c/$SC/push")" = 0 ] || fail_reason push-refused "unchanged-head push failed"
  [ "$((after - before))" -eq 1 ] || fail_reason duplicate-write "expected one upstream write, got $((after - before))"
  up_has_token "$tok" || fail_reason accepted-but-missing "unchanged-head commit missing upstream"
}

ld_E5() {
  setup_test aio || return
  local me=u02 folder="$(first_owned u02)" tok="e5-$$" before after
  work_clone "$me" e5 || { fail_reason setup "clone failed"; return; }
  up_change "e5-direct" "echo e5 >$folder/e5-direct.txt" || { fail_reason setup "direct head advance failed"; return; }
  before="$(m upstream requests receive-pack)"; small_commit e5 "$folder" "$tok" 128
  timed "$WORK/c/$SC/push" gx "$me" -C "$(D e5)" push origin HEAD:main
  after="$(m upstream requests receive-pack)"
  [ "$(res_rc "$WORK/c/$SC/push")" != 0 ] || fail_reason stale-accepted "stale push unexpectedly succeeded"
  grep -q "fetch first" "$WORK/c/$SC/push.out" || fail_reason wrong-refusal "stale view did not fail fetch first"
  [ "$after" = "$before" ] || fail_reason pack-uploaded "stale view sent a pack before refusal"
}

# ---------------------------------------------------------------------------------------------
# R-RIGHTS, Q1/Q2 and V1 — races involving permissions, the queue and per-view tips.
ld_R_RIGHTS() {
  setup_test aio || return
  local me=u01 folder tok="rr-$$" holder i x0 x1 fb
  folder="$(first_owned "$me")"; work_clone "$me" rr || { fail_reason setup "clone failed"; return; }
  small_commit rr "$folder" "$tok" 256
  relay_config upstream '{"delay_before_receive_pack_s":12,"fault_count":1}'
  timed "$WORK/c/$SC/held" gx "$me" -C "$(D rr)" push origin HEAD:main & holder=$!
  for i in $(seq 1 50); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.2; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "write hold not reached"; wait "$holder"; return; }
  up_change "rr-revoke" "grep -v '^  $me: write\$' '$folder/.permissions' >'$folder/.permissions.tmp' && mv '$folder/.permissions.tmp' '$folder/.permissions'" \
    || { fail_reason setup "permission revocation failed"; wait "$holder"; return; }
  wait "$holder"
  grep -q "fetch first" "$WORK/c/$SC/held.out" || fail_reason wrong-refusal "revoked race did not report fetch first"
  ! up_has_token "$tok" || fail_reason wrote-revoked-commit "revoked race wrote upstream"
  work_clone "$me" rr2 || { fail_reason setup "fresh clone failed"; return; }
  small_commit rr2 "$folder" "rr-after-$$" 64
  timed "$WORK/c/$SC/after" gx "$me" -C "$(D rr2)" push origin HEAD:main
  [ "$(res_rc "$WORK/c/$SC/after")" != 0 ] && grep -qi unauthorized "$WORK/c/$SC/after.out" \
    || fail_reason rights-not-revoked "post-revocation push was not unauthorized"
  ! up_has_token "rr-after-$$" || fail_reason revoked-commit-written "unauthorized commit reached upstream"

  x0="$(up_head)"
  fb="$(first_owned u03)"
  up_change "rr-x1" "echo x1 >'$fb/rr-x1.txt'" || { fail_reason setup "rollback setup failed"; return; }
  work_clone u03 rr_rb || { fail_reason setup "rollback clone failed"; return; }
  small_commit rr_rb "$fb" "rr-rb-$$" 64
  relay_config upstream '{"delay_before_info_refs_receive_s":12,"fault_count":1}'
  timed "$WORK/c/$SC/rollback" gx u03 -C "$(D rr_rb)" push origin HEAD:main & holder=$!
  for i in $(seq 1 60); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.1; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "rollback read did not reach relay"; wait "$holder"; return; }
  up_git update-ref refs/heads/main "$x0"
  wait "$holder"
  [ "$(res_rc "$WORK/c/$SC/rollback")" != 0 ] || fail_reason rollback-accepted "rollback push unexpectedly succeeded"
  grep -q "fetch first" "$WORK/c/$SC/rollback.out" \
    || fail_reason rollback-refusal "rollback push did not report fetch first"
  ! grep -q "push outcome unknown" "$WORK/c/$SC/rollback.out" \
    || fail_reason rollback-unknown "rollback push outcome was unknown"
  ! up_has_token "rr-rb-$$" || fail_reason rollback-written "rollback commit reached upstream"
  [ "$(up_head)" = "$x0" ] || fail_reason rollback-moved "upstream did not remain at rollback base"
}

ld_Q1() {
  setup_test aio || return
  local a=u01 b=u03 fa fb holder queued i
  fa="$(first_owned "$a")"; fb="$(first_owned "$b")"
  work_clone "$a" q1a && work_clone "$b" q1b || { fail_reason setup "clone failed"; return; }
  small_commit q1a "$fa" "q1-a-$$" 128; small_commit q1b "$fb" "q1-b-$$" 128
  relay_config upstream '{"hold_receive_pack_s":12,"fault_count":1}'
  timed "$WORK/c/$SC/holder" gx "$a" -C "$(D q1a)" push origin HEAD:main & holder=$!
  for i in $(seq 1 50); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.2; done
  timed "$WORK/c/$SC/queued" gx "$b" -C "$(D q1b)" push origin HEAD:main & queued=$!
  sleep 1
  up_change "q1-direct" "echo q1 >'$fa/q1-direct.txt'" \
    || { fail_reason setup "direct write failed"; wait "$holder" "$queued"; return; }
  wait "$holder" "$queued"
  [ "$(res_rc "$WORK/c/$SC/holder")" = 0 ] || fail_reason holder-refused "first queued test push failed"
  [ "$(res_rc "$WORK/c/$SC/queued")" = 0 ] || fail_reason queued-fetch-first "queued push was refused after a direct invisible write"
  ! grep -q "fetch first" "$WORK/c/$SC/queued.out" || fail_reason queued-stale "queued push saw fetch first"
  up_has_token "q1-a-$$" && up_has_token "q1-direct" && up_has_token "q1-b-$$" \
    || fail_reason accepted-but-missing "Q1 commits missing upstream"
}

ld_Q2() {
  setup_test aio GITACL_MAX_CONCURRENT_PUSHES=8 GITACL_PUSH_QUEUE_SECS=5 GITACL_PUSH_KEEPALIVE_SECS=1 || return
  local i holder r t0 code pid
  local pids=()
  for i in $(seq 1 9); do
    work_clone "$(printf 'u%02d' "$i")" "q2-$i" || { fail_reason setup "clone $i failed"; return; }
    small_commit "q2-$i" "$(first_owned "$(printf 'u%02d' "$i")")" "q2-$i-$$" 64
  done
  relay_config upstream '{"delay_before_receive_pack_s":25,"fault_count":1}'
  timed "$WORK/c/$SC/p1" gx u01 -C "$(D q2-1)" push origin HEAD:main & holder=$!
  for i in $(seq 1 60); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.1; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "queue holder did not reach upstream"; wait "$holder"; return; }
  for i in $(seq 2 8); do
    r="$WORK/c/$SC/p$i"; timed "$r" gx "$(printf 'u%02d' "$i")" -C "$(D q2-$i)" push origin HEAD:main &
    pids+=("$!")
  done
  sleep 2.4
  local cmd
  cmd="$(printf '%040d %s refs/heads/main' 0 "$(printf '1%.0s' $(seq 40))")"
  printf '%04x%s\0report-status\n0000' $((${#cmd} + 4 + 15)) "$cmd" >"$WORK/c/$SC/flush.req"
  local ninth="$WORK/c/$SC/p9" t0 code
  t0="$(now)"
  code="$(curl -sS -o "$ninth.out" -D "$ninth.h" -m 5 -w '%{http_code}' \
    -H "Authorization: Basic $(basic_of u09)" -H 'Content-Type: application/x-git-receive-pack-request' \
    --data-binary "@$WORK/c/$SC/flush.req" "$URL/git-receive-pack" 2>/dev/null || true)"
  measure ninth_status "$code"; measure ninth_seconds "$(since "$t0")" s
  [ "$code" = 503 ] || fail_reason queue-not-503 "ninth push returned HTTP $code"
  grep -qi '^retry-after:' "$ninth.h" || fail_reason queue-no-retry-after "ninth push lacked Retry-After"
  fcmp "$(since "$t0")" lt 1.0 || fail_reason queue-slow "ninth push was not immediate"
  wait "$holder"
  for pid in "${pids[@]}"; do wait "$pid" || true; done
  [ "$(res_rc "$WORK/c/$SC/p1")" = 0 ] && up_has_token "q2-1-$$" \
    || fail_reason queue-holder-failed "first queued push failed"
  for i in $(seq 2 8); do
    r="$WORK/c/$SC/p$i"
    [ "$(res_rc "$r")" != 0 ] || fail_reason queue-accepted "push $i unexpectedly accepted"
    grep -q "git-acl: too many pushes queued: retry in 30 s" "$r.out" \
      || fail_reason queue-timeout-message "push $i lacked queue timeout message"
    ! grep -q ': upstream:' "$r.out" || fail_reason queue-upstream "push $i reported upstream"
    ! up_has_token "q2-$i-$$" || fail_reason queue-wrote "queued commit $i reached upstream"
  done
}

ld_V1() {
  setup_test aio || return
  local a=u01 b=u02 c=u03 fb tok="v1-$$" h1 h2 h3 before after
  fb="$(first_owned "$b")"
  work_clone "$a" v1a && work_clone "$b" v1b && work_clone "$c" v1c || { fail_reason setup "clone failed"; return; }
  h1="$(gx "$a" -C "$(D v1a)" rev-parse HEAD)"; h2="$(gx "$b" -C "$(D v1b)" rev-parse HEAD)"; h3="$(gx "$c" -C "$(D v1c)" rev-parse HEAD)"
  up_change "v1-direct" "echo v1 >'$fb/v1-direct.txt'" || { fail_reason setup "view-tip setup failed"; return; }
  [ "$(gx "$a" ls-remote "$URL" refs/heads/main | awk '{print $1}')" = "$h1" ] || fail_reason view-tip-moved "u01 view tip changed"
  [ "$(gx "$b" ls-remote "$URL" refs/heads/main | awk '{print $1}')" != "$h2" ] || fail_reason view-tip-stale "u02 view tip did not change"
  [ "$(gx "$c" ls-remote "$URL" refs/heads/main | awk '{print $1}')" != "$h3" ] || fail_reason view-tip-stale "u03 view tip did not change"
  small_commit v1a "$(first_owned "$a")" "$tok" 128
  timed "$WORK/c/$SC/u01" gx "$a" -C "$(D v1a)" push origin HEAD:main
  [ "$(res_rc "$WORK/c/$SC/u01")" = 0 ] || fail_reason stale-view-refused "u01 stale push was not accepted on refreshed upstream head"
  up_has_token "$tok" || fail_reason accepted-but-missing "u01 commit missing upstream"
  small_commit v1b "$fb" "v1-u02-$$" 128
  before="$(m upstream requests receive-pack)"
  timed "$WORK/c/$SC/u02" gx "$b" -C "$(D v1b)" push origin HEAD:main
  after="$(m upstream requests receive-pack)"
  [ "$(res_rc "$WORK/c/$SC/u02")" != 0 ] || fail_reason stale-view-accepted "u02 stale push unexpectedly accepted"
  grep -q "fetch first" "$WORK/c/$SC/u02.out" || fail_reason wrong-refusal "u02 stale push did not report fetch first"
  [ "$after" = "$before" ] || fail_reason stale-upload "u02 stale push uploaded a pack"
}

# ---------------------------------------------------------------------------------------------
# F1, F2 — A push announced refused although written upstream.
# Defect F: `run_push` (push.rs) reports `upstream` (refused) whenever the write call fails or the
# tip cannot be re-read (step 10), even if the upstream already applied the write.
# Dec 11 (restart): the push of commit a893b47b was written on GitHub then announced refused,
# with "ALERT: write accepted by facet-engine but pushed commit does not match the view at the new tip".
# Requirement "Truthful push outcome" (NEW): if the commit is upstream, the client is told it
# was accepted (or, if the gateway cannot know, an explicit "outcome unknown" message), never
# "refused"; if the client is told it failed, the commit is not upstream.
UNKNOWN_OUTCOME="git-acl: push outcome unknown"
push_outcome_invariant() { # push_outcome_invariant <result file> <token>
  local r="$1" tok="$2" written=0
  up_has_token "$tok" && written=1
  measure client_rc "$(res_rc "$r")"
  measure commit_upstream "$written"
  if [ "$written" = 1 ] && [ "$(res_rc "$r")" != 0 ] && ! grep -q "$UNKNOWN_OUTCOME" "$r.out"; then
    fail_reason refused-but-written "commit written upstream but the client was told the push failed" \
      "$(grep -E 'git-acl|rejected|error|fatal' "$r.out")"
  fi
  if [ "$written" = 0 ] && [ "$(res_rc "$r")" = 0 ]; then
    fail_reason accepted-but-missing "client told the push was accepted, commit absent upstream"
  fi
}
# F1: the upstream applies the write, then the connection drops before its answer.
ld_F1() {
  setup_test aio || return
  local me=u01 folder tok r
  folder="$(first_owned "$me")"; tok="f1-$$"
  work_clone "$me" f1 || { fail_reason setup "clone failed"; return; }
  small_commit f1 "$folder" "$tok" 512
  relay_config upstream '{"drop_receive_pack":true,"fault_count":1}'
  r="$WORK/c/$SC/push"
  timed "$r" gx "$me" -C "$(D f1)" push origin HEAD:main
  measure faults_applied "$(m upstream faults)"
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "fault not applied"; return; }
  # The relay applies the write before dropping its answer: without the commit upstream the
  # scenario proves nothing.
  up_has_token "$tok" || { fail_reason setup "commit not written upstream: fault not reproduced"; return; }
  push_outcome_invariant "$r" "$tok"
  # The upstream tip is readable after the write: the push must be accepted, not "unknown".
  [ "$(res_rc "$r")" = 0 ] \
    || fail_reason not-accepted "commit written and tip readable but the push was not accepted" \
      "$(grep -E 'git-acl|rejected|error|fatal' "$r.out")"
  if gw_logs | grep "ALERT: write accepted by facet-engine" >/dev/null; then note "gateway logged the ALERT line"; fi
}
# F2: SIGTERM to the container while the upstream holds its answer to an applied write.
ld_F2() {
  setup_test aio || return
  local me=u01 folder tok r pid i
  folder="$(first_owned "$me")"; tok="f2-$$"
  work_clone "$me" f2 || { fail_reason setup "clone failed"; return; }
  small_commit f2 "$folder" "$tok" 512
  relay_config upstream '{"hold_receive_pack_s":20,"fault_count":1}'
  r="$WORK/c/$SC/push"
  timed "$r" gx "$me" -C "$(D f2)" push origin HEAD:main &
  pid=$!
  for i in $(seq 1 120); do [ "$(m upstream faults)" -ge 1 ] && break; sleep 0.25; done
  [ "$(m upstream faults)" -ge 1 ] || { fail_reason setup "fault not applied"; wait "$pid"; return; }
  sleep 1
  docker kill -s TERM "$GW_CONT" >/dev/null
  wait "$pid"
  up_has_token "$tok" || { fail_reason setup "commit not written upstream: fault not reproduced"; return; }
  push_outcome_invariant "$r" "$tok"
}

# ---------------------------------------------------------------------------------------------
# G1 — Graceful shutdown.
# Defect G: on SIGTERM, `stop_all` (dist/entrypoint.sh) stops FacetEngine at the same time as the
# gateway; the gateway drains its in-flight requests, but they fail because facet-engine is gone.
# Dec 11 (restart): 3 reads in flight failed with 503 "access rules unavailable" at 13:13:04.8.
# Requirement "Graceful shutdown": on SIGTERM, requests in flight complete (within 30 s) and new
# requests are refused immediately (connection refused or 503); the container exits with 0.
ld_G1() {
  setup_test aio || return
  local me=u01 r pid t0 code exitc i
  gx "$me" ls-remote "$URL" >/dev/null 2>&1
  # Slow upstream: one read in flight lasts ~12 s.
  relay_config upstream '{"latency_ms":1000}'
  r="$WORK/c/$SC/read"
  timed "$r" gx "$me" ls-remote "$URL" &
  pid=$!
  sleep 2
  t0="$(now)"
  docker kill -s TERM "$GW_CONT" >/dev/null
  sleep 0.5
  code="$(curl -s -o /dev/null -m 5 -w '%{http_code}' -H "Authorization: Basic $(basic_of u02)" \
    "$URL/info/refs?service=git-upload-pack" 2>/dev/null)"
  wait "$pid"
  for i in $(seq 1 60); do
    [ "$(docker inspect -f '{{.State.Running}}' "$GW_CONT" 2>/dev/null)" = false ] && break
    sleep 0.5
  done
  exitc="$(docker inspect -f '{{.State.ExitCode}}' "$GW_CONT" 2>/dev/null)"
  measure inflight_read_rc "$(res_rc "$r")"
  measure inflight_read_seconds "$(res_secs "$r")" s
  measure new_request_status "${code:-none}"
  measure stop_seconds "$(since "$t0")" s
  measure exit_code "$exitc"
  [ "$(res_rc "$r")" = 0 ] \
    || fail_reason inflight-failed-on-shutdown "read in flight at SIGTERM failed" "$(cat "$r.out")"
  case "$code" in 000 | 503) ;; *) fail_reason new-request-not-refused "request after SIGTERM answered $code (expected refused connection or 503)" ;; esac
  [ "$exitc" = 0 ] || fail_reason unclean-exit "container exit code $exitc after SIGTERM"
}

# ---------------------------------------------------------------------------------------------
# H1 — Silent connection during a long push.
# Defect H: the gateway sent nothing to the client until the push was fully processed; a host that
# closes idle connections (Railway: 5 min without data) cut long pushes.
# Dec 11, peak: 3 pushes cut after exactly 5 minutes without data (502 on the git side).
# Requirement "Push keepalive" (NEW): while a push is processed, the client receives data
# (progress or keepalive) at least every 10 s. The gateway sends Git's keepalive packet every
# GITACL_PUSH_KEEPALIVE_SECS (5 s). H1 gives that configured interval two seconds of scheduling
# margin, so a deployment using a longer interval is measured against its own setting instead of
# being reported as a false failure. The hold must have applied (push of at least 20 s, fault
# counted), otherwise the silence was never tested; the push must be written and git must print no
# error line.
ld_H1() {
  local keepalive="${GITACL_PUSH_KEEPALIVE_SECS:-5}"
  setup_test aio "GITACL_PUSH_KEEPALIVE_SECS=$keepalive" || return
  local me=u01 folder r gap secs tok="h1-$$" gap_limit
  folder="$(first_owned "$me")"
  work_clone "$me" h1 || { fail_reason setup "clone failed"; return; }
  client_relay_start || { fail_reason setup "client relay did not start"; return; }
  small_commit h1 "$folder" "$tok" 512
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS,\"hold_receive_pack_s\":25,\"fault_count\":1}"
  r="$WORK/c/$SC/push"
  timed "$r" gx "$me" -C "$(D h1)" push "$CURL" HEAD:main
  gap="$(m client max-gap receive-pack)"
  secs="$(res_secs "$r")"
  measure push_seconds "$secs" s
  measure longest_silence_seconds "$gap" s
  measure faults_applied "$(m upstream faults)"
  [ "$(m upstream faults)" -ge 1 ] && fcmp "$secs" ge 20 \
    || fail_reason setup "upstream hold not applied (push took ${secs}s)"
  [ "$(res_rc "$r")" = 0 ] || fail_reason push-refused "long push refused" "$(cat "$r.out")"
  up_has_token "$tok" || fail_reason push-not-written "long push not found upstream"
  ! grep -Eiq '^(error|fatal)|rejected|unexpected disconnect' "$r.out" \
    || fail_reason push-error-output "git printed an error during the long push" "$(cat "$r.out")"
  if [ "$keepalive" -eq 0 ]; then
    note "keepalive disabled; silence bound is not applicable"
  else
    gap_limit=$((keepalive + 2))
    fcmp "$gap" le "$gap_limit" \
      || fail_reason silent-push "client received nothing for ${gap}s during a ${secs}s push (limit ${gap_limit}s for ${keepalive}s keepalive)"
  fi
}

# ---------------------------------------------------------------------------------------------
# I1 — Reads refused with "access rules unavailable" under load (large profile and manual runs:
# needs ~2 min of saturation).
# Defect I: after a new head, reading the head and loading the rules go through FacetEngine, which
# serves upstream requests one at a time (defect B). With enough clients, a read waits longer
# than its budget and is refused with 503 "git-acl: access rules unavailable": either the head
# request to facet-engine times out (GITACL_UPSTREAM_TIMEOUT_SECS, 60 s; what this rig produces) or the
# per-repository rules loading lock gives up (`LOADING_WAIT`, 150 s, "rules loading timed out" in
# server/crates/core/src/acl_store.rs; what the Dec 11 instance logged).
# Dec 11, peak: two reads refused with "rules loading timed out" at 11:47.
# Requirement "Concurrent reads": no read is refused because rules loading or the head read waited
# behind other requests.
ld_I1() {
  setup_test aio || return
  local n="${LOAD_I1_CLIENTS:-60}" i u fails=0 unavailable lock facet_engine_timeout
  for i in $(seq 1 "$GEN_IDS"); do gx "$(printf 'u%02d' "$i")" ls-remote "$URL" >/dev/null 2>&1; done
  relay_config upstream '{"latency_ms":300}'
  up_change "i1: new head" "echo i1 >f-000/i1.txt"
  for i in $(seq 1 "$n"); do
    u="$(printf 'u%02d' $(( (i - 1) % GEN_IDS + 1 )))"
    timed "$WORK/c/$SC/r$i" gx "$u" ls-remote "$URL" &
  done
  wait
  unavailable=0
  for i in $(seq 1 "$n"); do
    [ "$(res_rc "$WORK/c/$SC/r$i")" = 0 ] && continue
    fails=$((fails + 1))
    grep "access rules unavailable" "$WORK/c/$SC/r$i.out" >/dev/null && unavailable=$((unavailable + 1))
  done
  lock="$(gw_logs | grep -c 'rules loading timed out')"
  facet_engine_timeout="$(gw_logs | grep -c 'facet-engine unreachable (head).*timed out')"
  measure clients "$n"
  measure failed_reads "$fails"
  measure refused_rules_unavailable "$unavailable"
  measure log_rules_loading_timed_out "$lock"
  measure log_facet_engine_head_timed_out "$facet_engine_timeout"
  [ "$unavailable" -eq 0 ] || fail_reason rules-unavailable-under-load \
    "$unavailable of $n concurrent reads refused with 'access rules unavailable' ($lock rules loading timeouts, $facet_engine_timeout facet-engine head timeouts in the log)"
  [ "$fails" -eq "$unavailable" ] || fail_reason read-failed "$((fails - unavailable)) of $n reads failed for another reason"
}

# ---------------------------------------------------------------------------------------------
# J1 — Isolation under concurrent reads and pushes (non-regression: held on Dec 11).
# Dec 11: commits by lt-ext in loadtest/lt-ext/ stayed invisible to lt-s and lt-m (4 of 4 checks)
# during concurrent pushes and reads; no commit ever visible to an identity without the right.
# Requirement "Isolation under load" (vue-filtree, "What an identity receives", restated under
# concurrency).
visible_ok() { # visible_ok <identity> <clone dir> <label>: tree and objects limited to the view
  local who="$1" dir="$2" label="$3" top allowed f bad="" pat hits
  allowed=" $(visible_to "$who" | tr '\n' ' ')"
  top="$(git -C "$dir" ls-tree --name-only origin/main 2>/dev/null)"
  for f in $top; do
    case "$allowed " in *" $f "*) ;; *) bad="$bad $f" ;; esac
  done
  [ -z "$bad" ] || fail_reason leak "$label: $who sees folders outside its view:$bad"
  # Markers (MARK.txt content, pushed tokens) of folders outside the view, searched in every
  # commit message and every file of every commit of the clone.
  pat="$dir.forbidden"
  awk -F'\t' -v a="$allowed " 'index(a, " " $1 " ") == 0 {print $4; print "j1-" $1 "-"}' "$DATA/manifest.tsv" >"$pat"
  hits="$(git -C "$dir" log --all --format=%B 2>/dev/null | grep -F -f "$pat" | sed -n '1,3p')"
  [ -z "$hits" ] || fail_reason leak "$label: $who received commit messages of other folders" "$hits"
  # shellcheck disable=SC2046
  hits="$(git -C "$dir" grep -l -F -f "$pat" $(git -C "$dir" rev-list --all 2>/dev/null) -- 2>/dev/null | sed -n '1,3p')"
  [ -z "$hits" ] || fail_reason leak "$label: $who received content of other folders" "$hits"
}
ld_J1() {
  setup_test aio || return
  local i u k pushers="u01 u02 u03" readers="u05 u06 u07 u08 u09 u10" end
  relay_config upstream '{"latency_ms":20}'
  for u in $pushers $readers wide; do work_clone "$u" "j1-$u" || { fail_reason setup "clone $u failed"; return; }; done
  end="$(perl -e 'print time + 30')"
  for u in $pushers; do
    ( f="$(first_owned "$u")"
      for k in 1 2; do
        small_commit "j1-$u" "$f" "j1-$f-$k" 256
        for _try in 1 2 3 4 5 6; do
          gx "$u" -C "$(D "j1-$u")" push -q origin HEAD:main >/dev/null 2>&1 && break
          gx "$u" -C "$(D "j1-$u")" pull -q --rebase origin main >/dev/null 2>&1
          sleep 1
        done
      done ) &
  done
  for u in $readers wide; do
    ( while [ "$(perl -e 'print time')" -lt "$end" ]; do
        gx "$u" -C "$(D "j1-$u")" fetch -q origin >/dev/null 2>&1
        git -C "$(D "j1-$u")" ls-tree --name-only origin/main >>"$(D "j1-$u").tops" 2>/dev/null
        sleep 1
      done ) &
  done
  wait
  for u in $readers wide; do
    visible_ok "$u" "$(D "j1-$u")" "during load"
    for k in $(sort -u "$(D "j1-$u").tops"); do
      visible_to "$u" | grep -x -- "$k" >/dev/null || fail_reason leak "during load: $u fetched folder $k"
    done
  done
  for u in $(echo "$GEN_IDENTITIES" | tr ' ' '\n' | sed -n '1,12p') wide; do
    work_clone "$u" "j1-final-$u" || { fail_reason setup "final clone $u failed"; continue; }
    visible_ok "$u" "$(D "j1-final-$u")" "after load"
  done
  local landed=0
  for u in $pushers; do for k in 1 2; do up_has_token "j1-$(first_owned "$u")-$k" && landed=$((landed + 1)); done; done
  measure commits_landed "$landed"
  measure leak_reasons "$(printf '%s' "$REASONS" | grep -c leak)"
  [ "$landed" -ge 1 ] || fail_reason setup "no push landed during the isolation run"
  store_checks end_of_load
  maintenance_checks end_of_load
  store_checks after_maintenance
}

# ---------------------------------------------------------------------------------------------
# P1 — Peak writer campaign. Fifty writers submit half to main and half to independent feature
# branches. Main intentionally starts from one shared tip, while feature branches exercise the
# branch write path. The gateway queue is deliberately bounded so HTTP 503 admission refusals
# and side-band write-queue timeouts are counted separately from stale-main refusals. This is
# the campaign counterpart to Dec 11's 1/50 accepted peak and records accepted-push p50/p95/p99
# latency separately from refusals.
p1_push() { GIT_TRACE_CURL=1 GIT_TRACE_CURL_NO_DATA=1 gx "$@"; }

p1_refusal_reason() {
  local series="$1" result="$2" reason
  if grep -Eq 'HTTP/[0-9.]+ 503([[:space:]]|$)' "$result.out"; then
    reason=http_503
  elif grep -Fqi 'git-acl: too many pushes queued' "$result.out"; then
    reason=queue_timeout
  elif grep -Eiq 'stale|non-fast-forward|fetch first|main changed' "$result.out"; then
    reason=stale_source
  elif grep -Fqi 'cannot create branch from the supplied source' "$result.out"; then
    reason=branch_create_stale
  elif grep -Eiq 'policy files can only be changed|write not allowed|denied' "$result.out"; then
    reason=policy_denied
  elif grep -Eiq 'cannot update branch|branch.*update' "$result.out"; then
    reason=branch_update
  else
    reason=unclassified
    note "P1 $series unclassified refusal $result"
    sed -n '1,20p' "$result.out" >&2 || :
  fi
  case "$series:$reason" in
    main:http_503) main_reason_503=$((main_reason_503 + 1)) ;;
    main:queue_timeout) main_reason_queue=$((main_reason_queue + 1)) ;;
    main:stale_source) main_reason_stale=$((main_reason_stale + 1)) ;;
    main:branch_create_stale) main_reason_create=$((main_reason_create + 1)) ;;
    main:policy_denied) main_reason_policy=$((main_reason_policy + 1)) ;;
    main:branch_update) main_reason_update=$((main_reason_update + 1)) ;;
    main:unclassified) main_reason_unclassified=$((main_reason_unclassified + 1)) ;;
    feature_update:http_503) feature_reason_503=$((feature_reason_503 + 1)) ;;
    feature_update:queue_timeout) feature_reason_queue=$((feature_reason_queue + 1)) ;;
    feature_update:stale_source) feature_reason_stale=$((feature_reason_stale + 1)) ;;
    feature_update:branch_create_stale) feature_reason_create=$((feature_reason_create + 1)) ;;
    feature_update:policy_denied) feature_reason_policy=$((feature_reason_policy + 1)) ;;
    feature_update:branch_update) feature_reason_update=$((feature_reason_update + 1)) ;;
    feature_update:unclassified) feature_reason_unclassified=$((feature_reason_unclassified + 1)) ;;
    feature_create_race:branch_create_stale) race_reason_create=$((race_reason_create + 1)) ;;
    feature_create_race:stale_source) race_reason_stale=$((race_reason_stale + 1)) ;;
    feature_create_race:http_503) race_reason_503=$((race_reason_503 + 1)) ;;
    feature_create_race:queue_timeout) race_reason_queue=$((race_reason_queue + 1)) ;;
    feature_create_race:unclassified) race_reason_unclassified=$((race_reason_unclassified + 1)) ;;
  esac
}

p1_measure_series() {
  local label="$1" attempts="$2" accepted="$3" accepted_times="$4" refusal_times="$5"
  local rate
  rate=0; [ "$attempts" -eq 0 ] || rate="$(calc "100 * $accepted / $attempts")"
  measure "peak_${label}_attempts" "$attempts"
  measure "peak_${label}_accepted" "$accepted"
  measure "peak_${label}_acceptance_rate" "$rate" percent
  if [ -n "$accepted_times" ]; then
    measure "peak_${label}_latency_p50_ms" "$(calc "1000 * $(stat_of p50 $accepted_times)")" ms
    measure "peak_${label}_latency_p95_ms" "$(calc "1000 * $(stat_of p95 $accepted_times)")" ms
    measure "peak_${label}_latency_p99_ms" "$(calc "1000 * $(stat_of p99 $accepted_times)")" ms
  else
    measure "peak_${label}_latency_p50_ms" 0 ms; measure "peak_${label}_latency_p95_ms" 0 ms; measure "peak_${label}_latency_p99_ms" 0 ms
  fi
  if [ -n "$refusal_times" ]; then
    measure "peak_${label}_refusal_p50_ms" "$(calc "1000 * $(stat_of p50 $refusal_times)")" ms
    measure "peak_${label}_refusal_p95_ms" "$(calc "1000 * $(stat_of p95 $refusal_times)")" ms
  else
    measure "peak_${label}_refusal_p50_ms" 0 ms; measure "peak_${label}_refusal_p95_ms" 0 ms
  fi
}

# p1_drop_branches: deletes every load-p1-* branch upstream.
p1_drop_branches() {
  local ref
  for ref in $(up_git for-each-ref --format='%(refname)' 'refs/heads/load-p1-*'); do
    up_git update-ref -d "$ref" || return
  done
}

# Separate product finding (#333): a colleague's branch that differs from main only in a folder I
# cannot read has the same visible tip as main, so the gateway refuses my branch creation as
# ambiguous. Counts creations by u08 with that branch open, then the same one once it is deleted.
p1_hidden_branch() {
  local folder alone=0 blocked=0 out="$WORK/c/$SC/hidden-branch"
  p1_drop_branches || { fail_reason setup "race branches could not be deleted upstream"; return; }
  folder="$(first_owned u06)"
  ! visible_to u08 | grep -Fx "$folder" >/dev/null \
    || { fail_reason setup "u08 reads $folder: the hidden branch would test nothing"; return; }
  work_clone u06 p1-hidden && small_commit p1-hidden "$folder" "p1-hidden-$$" 128 \
    && work_clone u08 p1-blocked && small_commit p1-blocked "$(first_owned u08)" "p1-blocked-$$" 128 \
    || { fail_reason setup "hidden branch clones failed"; return; }
  gx u06 -C "$(D p1-hidden)" push -q origin HEAD:refs/heads/load-p1-hidden >"$out-colleague.out" 2>&1 \
    || { fail_reason setup "hidden branch could not be created" "$(cat "$out-colleague.out")"; return; }
  if gx u08 -C "$(D p1-blocked)" push -q origin HEAD:refs/heads/load-p1-blocked >"$out-open.out" 2>&1; then :
  elif grep -F 'cannot create branch from the supplied source' "$out-open.out" >/dev/null; then blocked=1
  else fail_reason hidden-branch-unexpected-refusal "u08 was refused for another reason" "$(cat "$out-open.out")"; fi
  p1_drop_branches || { fail_reason setup "hidden branch could not be deleted upstream"; return; }
  gx u08 -C "$(D p1-blocked)" push -q origin HEAD:refs/heads/load-p1-alone >"$out-deleted.out" 2>&1 && alone=1 \
    || fail_reason hidden-branch-control "u08 cannot create a branch from main alone" "$(cat "$out-deleted.out")"
  measure peak_feature_create_refused_by_hidden_branch "$blocked"
  measure peak_feature_create_after_hidden_branch_deleted "$alone"
}

ld_P1() {
  setup_test aio GITACL_MAX_CONCURRENT_PUSHES="${LOAD_P1_MAX_CONCURRENT_PUSHES:-8}" \
    GITACL_PUSH_QUEUE_SECS="${LOAD_P1_QUEUE_SECS:-60}" \
    GITACL_PUSH_KEEPALIVE_SECS=1 || return
  local writers="${LOAD_PEAK_WRITERS:-50}" latency="${LOAD_P1_LATENCY_MS:-20}" \
    hold="${LOAD_P1_HOLD_SECONDS:-0}" i half user folder target dir result rc secs token
  local accepted=0 main_total=0 main_accepted=0 feature_total=0 feature_accepted=0
  local main_times="" feature_times="" main_refusals="" feature_refusals=""
  local http503=0 queue_ng=0 stale_refusals=0 http503_retry_after=0 http503_trace=0
  local stale_times="" http503_times="" accepted_ids="" base_main_count
  local race_total=0 race_accepted=0 race_times="" race_refusals="" race_accepted_ids=""
  local main_delta feature_landed branch_limit_active=0
  main_reason_503=0; main_reason_queue=0; main_reason_stale=0; main_reason_create=0
  main_reason_policy=0; main_reason_update=0; main_reason_unclassified=0
  feature_reason_503=0; feature_reason_queue=0; feature_reason_stale=0; feature_reason_create=0
  feature_reason_policy=0; feature_reason_update=0; feature_reason_unclassified=0
  race_reason_503=0; race_reason_queue=0; race_reason_stale=0; race_reason_create=0; race_reason_unclassified=0
  half=$((writers / 2))
  measure peak_run_label "${LOAD_P1_RUN_LABEL:-production-concurrency-8}"
  relay_config upstream "{\"latency_ms\":$latency,\"hold_receive_pack_s\":$hold,\"fault_count\":-1}"
  gateway_env="$(docker inspect "$GW_CONT" --format '{{range .Config.Env}}{{println .}}{{end}}' 2>/dev/null || true)"
  grep -q '^GITACL_BRANCH_CREATES_PER_HOUR=' <<<"$gateway_env" && branch_limit_active=1 || :
  measure peak_branch_creates_per_hour_active "$branch_limit_active"
  for i in $(seq 1 "$writers"); do
    user="u$(printf '%02d' $(( (i - 1) % 20 + 1 )))"; dir="p1-$i"
    work_clone "$user" "$dir" || { fail_reason setup "writer $i clone failed"; return; }
    folder="$(first_owned "$user")"
    # Feature branches are created upstream, all on the main tip: through the gateway, a branch whose
    # changes a writer cannot read would block that writer's own creation (measured at the end).
    [ "$i" -le "$half" ] || up_git update-ref "refs/heads/load-p1-$i" refs/heads/main \
      || { fail_reason setup "feature branch $i could not be created upstream"; return; }
    token="p1-$i-$$"; small_commit "$dir" "$folder" "$token" 256 || { fail_reason setup "writer $i commit failed"; return; }
  done
  base_main_count="$(up_count)"
  for i in $(seq 1 "$writers"); do
    user="u$(printf '%02d' $(( (i - 1) % 20 + 1 )))"; dir="p1-$i"
    if [ "$i" -le "$half" ]; then target="HEAD:main"; main_total=$((main_total + 1)); else target="HEAD:refs/heads/load-p1-$i"; feature_total=$((feature_total + 1)); fi
    result="$WORK/c/$SC/push-$i"; timed "$result" p1_push "$user" -C "$(D "$dir")" push -q origin "$target" &
  done
  wait
  for i in $(seq 1 "$writers"); do
    result="$WORK/c/$SC/push-$i"; rc="$(res_rc "$result")"; secs="$(res_secs "$result")"
    if [ "$rc" = 0 ]; then
      accepted=$((accepted + 1)); accepted_ids="$accepted_ids $i"
      if [ "$i" -le "$half" ]; then main_accepted=$((main_accepted + 1)); main_times="$main_times $secs"; else feature_accepted=$((feature_accepted + 1)); feature_times="$feature_times $secs"; fi
    else
      if [ "$i" -le "$half" ]; then main_refusals="$main_refusals $secs"; p1_refusal_reason main "$result"; else feature_refusals="$feature_refusals $secs"; p1_refusal_reason feature_update "$result"; fi
      if grep -Eq 'HTTP/[0-9.]+ 503([[:space:]]|$)' "$result.out"; then
        http503=$((http503 + 1)); http503_times="$http503_times $secs"
        grep -Eiq 'Retry-After' "$result.out" && http503_retry_after=$((http503_retry_after + 1)) || :
        grep -Eq '<= Recv header: HTTP/[0-9.]+ 503' "$result.out" && http503_trace=$((http503_trace + 1)) || :
      fi
      grep -Fq 'git-acl: too many pushes queued' "$result.out" && queue_ng=$((queue_ng + 1)) || :
      if [ "$i" -le "$half" ] && grep -Eiq 'stale|non-fast-forward|fetch first|main changed' "$result.out"; then stale_refusals=$((stale_refusals + 1)); stale_times="$stale_times $secs"; fi
    fi
  done
  p1_measure_series main "$main_total" "$main_accepted" "$main_times" "$main_refusals"
  p1_measure_series feature_update "$feature_total" "$feature_accepted" "$feature_times" "$feature_refusals"
  measure peak_push_attempts "$writers"; measure peak_push_accepted "$accepted"
  measure peak_push_http_503 "$http503"; measure peak_push_503_retry_after "$http503_retry_after"; measure peak_push_503_trace_samples "$http503_trace"
  measure peak_push_queue_timeout_ng "$queue_ng"; measure peak_push_stale_main_refusals "$stale_refusals"
  main_delta=$(( $(up_count) - base_main_count )); measure peak_upstream_main_delta "$main_delta"
  for i in $accepted_ids; do
    token="p1-$i-$$"
    if [ "$i" -le "$half" ]; then up_has_token "$token" || fail_reason accepted-push-missing-upstream "accepted main push $i missing upstream token $token"
    else up_git log --format=%s "refs/heads/load-p1-$i" | grep -F "load: $token" >/dev/null || fail_reason accepted-push-missing-upstream "accepted feature push $i missing upstream branch load-p1-$i"; fi
  done
  [ "$main_delta" -eq "$main_accepted" ] || fail_reason upstream-main-delta-mismatch "main advanced by $main_delta commits for $main_accepted accepted main pushes"
  feature_landed=0
  for i in $(seq $((half + 1)) "$writers"); do token="p1-$i-$$"; up_git log --format=%s "refs/heads/load-p1-$i" 2>/dev/null | grep -F "load: $token" >/dev/null && feature_landed=$((feature_landed + 1)) || :; done
  measure peak_feature_upstream_commits "$feature_landed"; [ "$feature_landed" -eq "$feature_accepted" ] || fail_reason feature-upstream-delta-mismatch "feature branches landed $feature_landed commits for $feature_accepted accepted updates"

  # The two creation measures below each start from main alone.
  p1_drop_branches || { fail_reason setup "feature branches could not be deleted upstream"; return; }
  # Separate product finding: u01 creates five branches from one main tip while u20 pushes to main
  # in a folder that u01 reads, which moves that tip. Creations checked after it are refused.
  folder="$(first_owned u20)"
  visible_to u01 | grep -Fxq "$folder" || { fail_reason setup "u01 does not read $folder: the race would test nothing"; return; }
  for i in 1 2 3 4 5; do
    work_clone u01 "p1-race-$i" && small_commit "p1-race-$i" "$(first_owned u01)" "p1-race-$i-$$" 128 \
      || { fail_reason setup "race clone $i failed"; return; }
  done
  work_clone u20 p1-race-main && small_commit p1-race-main "$folder" "p1-race-main-$$" 128 \
    || { fail_reason setup "race main clone failed"; return; }
  for i in 1 2 3 4 5; do
    # The main push starts in the middle of the creations.
    [ "$i" -ne 3 ] || timed "$WORK/c/$SC/race-main" p1_push u20 -C "$(D p1-race-main)" push -q origin HEAD:main &
    result="$WORK/c/$SC/race-$i"; timed "$result" p1_push u01 -C "$(D "p1-race-$i")" push -q origin "HEAD:refs/heads/load-p1-race-$i" &
  done
  wait
  measure peak_feature_create_race_main_accepted "$([ "$(res_rc "$WORK/c/$SC/race-main")" = 0 ] && echo 1 || echo 0)"
  for i in 1 2 3 4 5; do
    result="$WORK/c/$SC/race-$i"; race_total=$((race_total + 1)); rc="$(res_rc "$result")"; secs="$(res_secs "$result")"
    if [ "$rc" = 0 ]; then race_accepted=$((race_accepted + 1)); race_times="$race_times $secs"; race_accepted_ids="$race_accepted_ids $i"; else race_refusals="$race_refusals $secs"; p1_refusal_reason feature_create_race "$result"; fi
  done
  measure peak_feature_create_race_attempts "$race_total"; measure peak_feature_create_race_accepted "$race_accepted"
  if [ -n "$race_times" ]; then measure peak_feature_create_race_p50_ms "$(calc "1000 * $(stat_of p50 $race_times)")" ms; measure peak_feature_create_race_p95_ms "$(calc "1000 * $(stat_of p95 $race_times)")" ms; measure peak_feature_create_race_p99_ms "$(calc "1000 * $(stat_of p99 $race_times)")" ms; fi
  p1_hidden_branch
  measure peak_main_refusal_reason_http_503 "$main_reason_503"; measure peak_main_refusal_reason_queue_timeout "$main_reason_queue"; measure peak_main_refusal_reason_stale_source "$main_reason_stale"; measure peak_main_refusal_reason_branch_create_stale "$main_reason_create"; measure peak_main_refusal_reason_policy_denied "$main_reason_policy"; measure peak_main_refusal_reason_branch_update "$main_reason_update"; measure peak_main_refusal_reason_unclassified "$main_reason_unclassified"
  measure peak_feature_update_refusal_reason_http_503 "$feature_reason_503"; measure peak_feature_update_refusal_reason_queue_timeout "$feature_reason_queue"; measure peak_feature_update_refusal_reason_stale_source "$feature_reason_stale"; measure peak_feature_update_refusal_reason_branch_create_stale "$feature_reason_create"; measure peak_feature_update_refusal_reason_policy_denied "$feature_reason_policy"; measure peak_feature_update_refusal_reason_branch_update "$feature_reason_update"; measure peak_feature_update_refusal_reason_unclassified "$feature_reason_unclassified"
  measure peak_feature_create_race_refusal_reason_http_503 "$race_reason_503"; measure peak_feature_create_race_refusal_reason_queue_timeout "$race_reason_queue"; measure peak_feature_create_race_refusal_reason_stale_source "$race_reason_stale"; measure peak_feature_create_race_refusal_reason_branch_create_stale "$race_reason_create"; measure peak_feature_create_race_refusal_reason_unclassified "$race_reason_unclassified"
  measure peak_push_writers "$writers"; measure peak_push_acceptance_rate "$(calc "100 * $accepted / $writers")" percent
  [ "$accepted" -gt 0 ] || fail_reason peak-no-accepted-push "none of $writers concurrent pushes was accepted"
  [ "$http503" -gt 0 ] || [ "$queue_ng" -gt 0 ] || note "no queue timeout observed at this runner speed"
  store_checks end_of_load; maintenance_checks end_of_load; store_checks after_maintenance
}

# ---------------------------------------------------------------------------------------------
# K1 — Propagation of an accepted commit (non-regression: held on Dec 11).
# Dec 11: after an accepted push, another reader of the folder received it 3.3-6.0 s later.
# Requirement "Propagation": an accepted commit is received by another reader of the folder on
# its next fetch, within 10 s in front of GitHub.
ld_K1() {
  setup_test aio || return
  local a=u01 b=u02 folder tok t0 seen="" i
  folder="$(first_owned "$a")"; tok="k1-$$"
  work_clone "$a" k1a && work_clone "$b" k1b || { fail_reason setup "clone failed"; return; }
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  small_commit k1a "$folder" "$tok" 256
  gx "$a" -C "$(D k1a)" push -q origin HEAD:main >"$WORK/c/$SC/push.out" 2>&1 \
    || { fail_reason push-refused "push refused" "$(cat "$WORK/c/$SC/push.out")"; return; }
  t0="$(now)"
  for i in $(seq 1 30); do
    gx "$b" -C "$(D k1b)" fetch -q origin >/dev/null 2>&1
    if git -C "$(D k1b)" log --format=%s origin/main | grep -- "$tok" >/dev/null; then seen="$(since "$t0")"; break; fi
  done
  measure propagation_seconds "${seen:-never}" s
  [ -n "$seen" ] || { fail_reason propagation-missing "the commit never reached the other reader"; return; }
  fcmp "$seen" le 10 || fail_reason propagation-slow "commit received after ${seen}s (limit 10 s)"
}

# ---------------------------------------------------------------------------------------------
# L1 — Cost independent of history length (non-regression: held on Dec 11).
# Theoretical risk: `moves_at` (server/crates/core/src/acl_store.rs) walks the history of each new
# head down to the oldest rights state, 500 commits per facet-engine request.
# Dec 11: from 47 to 1000 commits since putting into service, ls-remote stayed at 2.1-2.2 s and
# incremental fetch at 3.2-3.4 s.
# Requirement "History length": no-op command cost and upstream operations do not grow with the
# number of commits since putting into service (600 here: two history pages).
ld_L1() {
  setup_test aio || return
  local me=u01 i before="" after="" first n="${LOAD_L1_COMMITS:-600}" ops_b ops_a r
  gx "$me" ls-remote "$URL" >/dev/null 2>&1
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  for i in 1 2 3 4 5; do timed "$WORK/c/$SC/b$i" gx "$me" ls-remote "$URL"; before="$before $(res_secs "$WORK/c/$SC/b$i")"; done
  relay_reset upstream; gx "$me" ls-remote "$URL" >/dev/null 2>&1; ops_b="$(m upstream ops)"
  # n commits since putting into service, written directly upstream (outside u01's view).
  up_exec sh -c "set -e; rm -rf /tmp/w; git clone -q $REPO_PATH /tmp/w; cd /tmp/w;
    git config user.name setup; git config user.email setup@example.test;
    i=0; while [ \$i -lt $n ]; do i=\$((i+1)); echo \$i >f-039/history-l1.txt; git add -A; git commit -q -m \"l1 \$i\"; done;
    git push -q origin HEAD:main; cd /; rm -rf /tmp/w" >/dev/null || { fail_reason setup "history writing failed"; return; }
  r="$WORK/c/$SC/first"
  timed "$r" gx "$me" ls-remote "$URL"; first="$(res_secs "$r")"
  for i in 1 2 3 4 5; do timed "$WORK/c/$SC/a$i" gx "$me" ls-remote "$URL"; after="$after $(res_secs "$WORK/c/$SC/a$i")"; done
  relay_reset upstream; gx "$me" ls-remote "$URL" >/dev/null 2>&1; ops_a="$(m upstream ops)"
  measure commits_added "$n"
  measure noop_seconds_p50_before "$(stat_of p50 $before)" s
  measure noop_seconds_p50_after "$(stat_of p50 $after)" s
  measure first_read_after_new_head_seconds "$first" s
  measure upstream_operations_before "$ops_b"
  measure upstream_operations_after "$ops_a"
  local lim; lim="$(calc "1.25 * $(stat_of p50 $before) + 0.2")"
  fcmp "$(stat_of p50 $after)" le "$lim" \
    || fail_reason history-cost "no-op p50 $(stat_of p50 $after)s after $n commits vs $(stat_of p50 $before)s before (limit ${lim}s)"
  [ "$ops_a" -le "$ops_b" ] || fail_reason history-cost "upstream operations per command grew from $ops_b to $ops_a"
  local lf; lf="$(calc "$(stat_of p50 $before) + 5")"
  fcmp "$first" le "$lf" || fail_reason history-first-read "first read after $n new commits took ${first}s (limit ${lf}s)"
}

# ---------------------------------------------------------------------------------------------
# M1 — Restart without losing accepted commits (non-regression: held on Dec 11).
# Dec 11: `railway restart`, service back alone in ~1 min 40 s, no accepted commit lost, views
# recomputed on first access (2-5 s), repository admin full clone correct afterwards (69 s, 1.35 GiB).
# Requirement "Restart": the instance becomes ready again by itself, every accepted commit is
# upstream, and a full clone after the restart matches the upstream.
ld_M1() {
  setup_test aio || return
  local me=u01 folder k toks="" t0 ok_all=1
  folder="$(first_owned "$me")"
  work_clone "$me" m1 || { fail_reason setup "clone failed"; return; }
  for k in 1 2 3; do
    small_commit m1 "$folder" "m1-$$-$k" 256
    gx "$me" -C "$(D m1)" push -q origin HEAD:main >"$WORK/c/$SC/push$k.out" 2>&1 \
      || fail_reason push-refused "push $k refused before restart" "$(cat "$WORK/c/$SC/push$k.out")"
    toks="$toks m1-$$-$k"
  done
  t0="$(now)"
  docker restart -t 30 "$GW_CONT" >/dev/null || { fail_reason setup "docker restart failed"; return; }
  gw_url
  if gw_wait_ready "${LOAD_RESTART_READY_S:-120}"; then
    measure restart_to_ready_seconds "$(since "$t0")" s
  else
    fail_reason restart-not-ready "not ready ${LOAD_RESTART_READY_S:-120}s after restart"; return
  fi
  for k in $toks; do up_has_token "$k" || { fail_reason lost-commit "accepted commit $k missing upstream"; ok_all=0; }; done
  work_clone admin m1-admin || { fail_reason clone-after-restart "repository admin clone failed after restart"; return; }
  [ "$(git -C "$(D m1-admin)" rev-parse HEAD)" = "$(up_head)" ] \
    || fail_reason clone-after-restart "repository admin clone head differs from upstream"
  [ "$(git -C "$(D m1-admin)" rev-parse 'HEAD^{tree}')" = "$(up_git rev-parse 'main^{tree}' | tr -d '\r')" ] \
    || fail_reason clone-after-restart "repository admin clone tree differs from upstream"
  work_clone "$me" m1-after || { fail_reason clone-after-restart "clone of $me failed after restart"; return; }
  for k in $toks; do
    [ -f "$(D m1-after)/$folder/$k.txt" ] || fail_reason clone-after-restart "$me's clone misses $k after restart"
  done
}

# ---------------------------------------------------------------------------------------------
# N1 — Cold start on a big repository (non-regression: held on Dec 11).
# Dec 11: new instance ready ~1 min 40 s after a restart (facet-engine downloads the whole repository);
# clone of the largest view (lt-l, 36 folders, 1016 MiB) in 44 s cold, 41 s warm.
# Requirement "Cold start": a fresh instance answers /ready 200 by itself and serves a first full
# clone; clone of a ~22-folder view < 2 min in front of GitHub (large profile).
ld_N1() {
  REASONS=""
  rm -rf "$WORK/c/$SC"; mkdir -p "$WORK/c/$SC"
  dataset_load || { fail_reason setup "dataset loading failed"; return; }
  relay_clean upstream
  local budget=60 clone_budget=30 t0 r
  [ "$PROFILE" = large ] && budget=600 && clone_budget=120
  GW_READY_TIMEOUT="$budget" gw_start aio \
    || { fail_reason cold-start-not-ready "fresh instance not ready within ${budget}s"; return; }
  measure cold_start_ready_seconds "$READY_AFTER" s
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  r="$WORK/c/$SC/wide"
  t0="$(now)"
  work_clone wide n1-wide; echo "$? $(since "$t0")" >"$r"
  measure wide_view_clone_seconds "$(res_secs "$r")" s
  measure wide_view_folders "$(git -C "$(D n1-wide)" ls-tree -d --name-only HEAD 2>/dev/null | wc -l | tr -d ' ')"
  [ "$(res_rc "$r")" = 0 ] || { fail_reason cold-start-clone "first clone of the wide view failed"; return; }
  fcmp "$(res_secs "$r")" le "$clone_budget" \
    || fail_reason view-clone-slow "first clone of a $(git -C "$(D n1-wide)" ls-tree -d --name-only HEAD | wc -l | tr -d ' ')-folder view took $(res_secs "$r")s (limit ${clone_budget}s)"
  relay_config upstream '{"latency_ms":0}'
  t0="$(now)"
  work_clone admin n1-admin || { fail_reason cold-start-clone "repository admin full clone failed"; return; }
  measure full_clone_seconds "$(since "$t0")" s
  [ "$(git -C "$(D n1-admin)" rev-parse 'HEAD^{tree}')" = "$(up_git rev-parse 'main^{tree}' | tr -d '\r')" ] \
    || fail_reason cold-start-clone "repository admin full clone differs from upstream"
}

# ---------------------------------------------------------------------------------------------
# upstream relay, but no upstream fetch operation or meaningful upload-pack payload is generated.
ld_R2() {
  setup_test aio || return
  relay_reset upstream
  local r u01dir u02dir folder ops bytes before_tip
  work_clone u01 r2-u01 || { fail_reason clone-failed "u01 cold clone failed"; return; }
  work_clone u02 r2-u02 || { fail_reason clone-failed "u02 cold clone failed"; return; }
  u01dir="$(D r2-u01)"; u02dir="$(D r2-u02)"
  visible_ok u01 "$u01dir" "R2 u01 clone"
  visible_ok u02 "$u02dir" "R2 u02 clone"
  ops="$(m upstream ops)"; bytes="$(m upstream bytes upload-pack)"
  measure upstream_git_operations "$ops"
  measure upstream_upload_pack_bytes "$bytes"
  [ "$ops" -eq 0 ] || fail_reason upstream-fetch-operation "$ops upstream fetch operations during local reads (limit 0)"
  [ "$bytes" -lt 16384 ] || fail_reason upstream-upload-bytes "$bytes upstream upload-pack bytes during local reads (limit 16384)"

  folder="$(first_owned u01)"
  small_commit r2-u01 "$folder" "r2-$$" 64
  relay_config upstream "{\"latency_ms\":$GITHUB_LATENCY_MS}"
  before_tip="$(git -C "$u02dir" rev-parse origin/main)"
  gx u01 -C "$u01dir" push -q origin HEAD:main >"$WORK/c/$SC/push.out" 2>&1 \
    || { fail_reason push-failed "R2 upstream push failed" "$(cat "$WORK/c/$SC/push.out")"; return; }
  timed "$WORK/c/$SC/incremental-fetch" gx u02 -C "$u02dir" fetch -q origin
  r="$WORK/c/$SC/incremental-fetch"
  [ "$(res_rc "$r")" = 0 ] || fail_reason fetch-failed "R2 incremental fetch failed"
  [ "$(git -C "$u02dir" rev-parse origin/main)" != "$before_tip" ] \
    || fail_reason fetch-stale "R2 incremental fetch did not update origin/main"
  measure incremental_fetch_seconds "$(res_secs "$r")" s
  fcmp "$(res_secs "$r")" lt 5 || fail_reason incremental-fetch-slow "R2 incremental fetch took $(res_secs "$r")s (limit 5s)"
}
