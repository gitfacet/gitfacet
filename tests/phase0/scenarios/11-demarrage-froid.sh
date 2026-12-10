#!/usr/bin/env bash
# Measurement: first clone after cold josh-proxy restart, ~50 MB repository.
. "$(dirname "$0")/../lib/common.sh"
scenario 11 "OBSERVATION" "First-clone latency after cold restart on a ~50 MB repo (measurement only, no threshold)"
env_ensure

# Bulk repo: 250 commits, each adding or replacing a 200 KB random file
# (incompressible, non-deterministic content: only timings are recorded).
new_upstream git s11
S="$WORK/s11"; git init -q "$S"
{
  i=1
  while [ "$i" -le 250 ]; do
    printf 'commit refs/heads/main\ncommitter Gen <gen@example.invalid> %d +0000\ndata <<FIN\nbulk %d\nFIN\n' $((1767225600 + i * 60)) "$i"
    printf 'M 100644 inline bulk/d%d/f%d.bin\ndata 200000\n' $((i % 10)) $((i % 25))
    head -c 200000 /dev/urandom; printf '\n'
    if [ $((i % 10)) -eq 0 ]; then
      printf 'M 100644 inline company-brain/SKILL.md\ndata <<FIN\nskill %d\nFIN\n' "$i"
    fi
    i=$((i + 1))
  done
} | git -C "$S" fast-import --quiet
git -C "$S" push -q "$UPSTREAM/git/s11.git" main
say "upstream repo: $(git -C "$S" rev-list --count main) commits, $(( $(pack_bytes "$S") / 1048576 )) MiB pack"

TIMEFORMAT='%R'
timed_clone() { # timed_clone <filter> <dir> -> prints duration in seconds
  rm -rf "$2"
  { time git clone -q "$(view_url s11 "$1")" "$2" >/dev/null 2>&1; } 2>&1
}
V1=':[::company-brain/,::bulk/d1/]'
V2=':[::company-brain/,::bulk/d2/]'
josh_restart_clean
t_cold="$(timed_clone "$V1" "$WORK/c1")"
ok1="$(git -C "$WORK/c1" rev-parse -q --verify HEAD >/dev/null && echo ok || echo fail)"
t_warm="$(timed_clone "$V1" "$WORK/c2")"
t_other="$(timed_clone "$V2" "$WORK/c3")"
t_full="$(timed_clone ':/' "$WORK/c4")"
say "first clone after cold restart (mirror + filtering): ${t_cold}s — view $V1"
say "same view, warm josh                               : ${t_warm}s"
say "other view, warm mirror but uncached filter        : ${t_other}s — view $V2"
say "full view :/ (warm josh)                           : ${t_full}s"
say "size of view $V1: $(( $(pack_bytes "$WORK/c1") / 1024 )) KiB, $(git -C "$WORK/c1" rev-list --count HEAD) commits"
obs "first cold clone on ~50 MB" "ok" "$ok1"
finish
