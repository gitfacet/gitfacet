# shellcheck shell=bash
# Shared library for the phase 0 test harness. Compatible with bash 3.2 (macOS).
# Sourced by run.sh and by each scenario.

set -u -o pipefail

PHASE0_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# josh version: from versions.env, unless both JOSH_TAG and JOSH_DIGEST are supplied
# together in the environment (for testing another version ad hoc).
_jt="${JOSH_TAG:-}"; _jd="${JOSH_DIGEST:-}"
# shellcheck disable=SC1091
. "$PHASE0_DIR/versions.env"
if [ -n "$_jt" ] && [ -n "$_jd" ]; then JOSH_TAG="$_jt"; JOSH_DIGEST="$_jd"; fi
export JOSH_TAG JOSH_DIGEST
PROJECT=gitacl-phase0
COMPOSE=(docker compose -p "$PROJECT" --env-file "$PHASE0_DIR/versions.env" -f "$PHASE0_DIR/compose.yaml")

# ---------------------------------------------------------------------------
# Host-side git: isolated from user configuration, never prompts.
# ---------------------------------------------------------------------------
WORK="$(mktemp -d "${TMPDIR:-/tmp}/gitacl-phase0.XXXXXX")"
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL="$WORK/gitconfig"
export GIT_TERMINAL_PROMPT=0
export GIT_ASKPASS=/usr/bin/false
export SSH_ASKPASS=/usr/bin/false
cat >"$GIT_CONFIG_GLOBAL" <<'EOF'
[user]
	name = Phase0 Tester
	email = tester@phase0.invalid
[init]
	defaultBranch = main
[advice]
	detachedHead = false
	skippedCherryPicks = false
[protocol]
	version = 2
[fetch]
	unpackLimit = 1
[transfer]
	unpackLimit = 1
[gc]
	auto = 0
[commit]
	gpgsign = false
[credential]
	helper =
EOF

cleanup_work() { rm -rf "$WORK"; }

# Deterministic clock: each commit advances by one minute starting 2026-01-01.
TICK_FILE="$WORK/tick"
echo 0 >"$TICK_FILE"
det_commit() { # det_commit <dir> <message> [author]
  local dir="$1" msg="$2" who="${3:-Alice Martin}" t
  t=$(($(cat "$TICK_FILE") + 1)); echo "$t" >"$TICK_FILE"
  local d="@$((1767225600 + t * 60)) +0000"
  git -C "$dir" add -A
  GIT_AUTHOR_NAME="$who" GIT_AUTHOR_EMAIL="$(echo "$who" | tr 'A-Z ' 'a-z.')@example.invalid" \
  GIT_COMMITTER_NAME="$who" GIT_COMMITTER_EMAIL="$(echo "$who" | tr 'A-Z ' 'a-z.')@example.invalid" \
  GIT_AUTHOR_DATE="$d" GIT_COMMITTER_DATE="$d" \
    git -C "$dir" commit -q --allow-empty -m "$msg"
  git -C "$dir" rev-parse HEAD
}
reset_tick() { echo "${1:-0}" >"$TICK_FILE"; }

# Client-side commit (inside a view): fixed identity and timestamp as well.
client_commit() { # client_commit <dir> <message> <author>
  det_commit "$@"
}

# ---------------------------------------------------------------------------
# Docker environment
# ---------------------------------------------------------------------------
resolve_ports() {
  JOSH_PORT="$("${COMPOSE[@]}" port josh 8000 2>/dev/null | sed 's/.*://')"
  UP_PORT="$("${COMPOSE[@]}" port upstream 80 2>/dev/null | sed 's/.*://')"
  GW_PORT="$("${COMPOSE[@]}" port gateway 8080 2>/dev/null | sed 's/.*://')"
  JOSHV_PORT="$("${COMPOSE[@]}" port josh-vanilla 8000 2>/dev/null | sed 's/.*://')"
  JOSH="http://127.0.0.1:${JOSH_PORT}"
  JOSH_VANILLA="http://127.0.0.1:${JOSHV_PORT}"
  UPSTREAM="http://127.0.0.1:${UP_PORT}"
  GATEWAY="http://127.0.0.1:${GW_PORT}"
  export JOSH_PORT UP_PORT GW_PORT JOSHV_PORT JOSH JOSH_VANILLA UPSTREAM GATEWAY
}

# Run a command, saving stdout+stderr in $OUT and exit code in $RC.
run() { OUT="$("$@" 2>&1)"; RC=$?; }
# First line of $OUT matching a pattern (to quote concise evidence).
grep1() { printf '%s\n' "$OUT" | grep -m1 -E "$1" | sed 's/^[[:space:]]*//'; }

env_running() {
  [ -n "$("${COMPOSE[@]}" ps -q --status running josh 2>/dev/null)" ] &&
    [ -n "$("${COMPOSE[@]}" ps -q --status running upstream 2>/dev/null)" ]
}

wait_josh() { # wait until josh-proxy actually responds (git ls-remote through it)
  local base="${1:-$JOSH}" i
  for i in $(seq 1 120); do
    if git ls-remote "$base/git/ping.git" >/dev/null 2>&1; then return 0; fi
    sleep 0.5
  done
  echo "josh-proxy not responding on $base" >&2
  "${COMPOSE[@]}" logs --tail 30 josh >&2
  return 1
}

env_up() {
  echo "Starting environment ($PROJECT, josh-proxy $JOSH_TAG)..."
  "${COMPOSE[@]}" up -d --build --wait --quiet-pull >"$WORK/compose-up.log" 2>&1 || {
    cat "$WORK/compose-up.log" >&2; return 1; }
  resolve_ports
  up_exec new-repo git ping
  local p="$WORK/ping"; git init -q "$p"; det_commit "$p" "ping" >/dev/null
  git -C "$p" push -q "$UPSTREAM/git/ping.git" HEAD:main
  wait_josh && wait_josh "$JOSH_VANILLA"
}

env_down() {
  "${COMPOSE[@]}" down -v --remove-orphans -t 3 >/dev/null 2>&1 || true
}

# Call at the top of each scenario. If the environment was not started by run.sh,
# the scenario starts and tears it down on exit.
OWN_ENV=0
env_ensure() {
  if [ "${GITACL_ENV_MANAGED:-0}" = 1 ]; then
    trap cleanup_work EXIT
    resolve_ports
  else
    trap 'env_down; cleanup_work' EXIT
    env_down
    env_up || exit 3
    OWN_ENV=1
  fi
}

# Clean-restart josh-proxy (container recreated: cache and mirror wiped).
josh_restart_clean() {
  "${COMPOSE[@]}" rm -sfv josh >/dev/null 2>&1
  "${COMPOSE[@]}" up -d --wait josh >/dev/null 2>&1
  resolve_ports
  wait_josh
}

up_exec() { "${COMPOSE[@]}" exec -T upstream "$@"; }
# Run git inside an upstream repo: up_git <git|private> <name> <args...>
up_git() { local root="$1" name="$2"; shift 2; up_exec git -C "/srv/$root/$name.git" "$@"; }
new_upstream() { up_exec new-repo "$1" "$2"; }

# URL of a josh view. Encodes filter characters for the URL (<, >, ", space).
enc_filter() { printf '%s' "$1" | sed -e 's/%/%25/g' -e 's/</%3C/g' -e 's/>/%3E/g' -e 's/"/%22/g' -e 's/ /%20/g'; }
view_url() { # view_url <name> <filter> [git|private]
  echo "$JOSH/${3:-git}/$1.git$(enc_filter "$2").git"
}

# ---------------------------------------------------------------------------
# Deterministic dataset inspired by brain/ (docs/permissions-spec.md).
# Every file contains a unique marker so content leaks can be detected.
# ---------------------------------------------------------------------------
write() { mkdir -p "$(dirname "$1")"; printf '%s\n' "$2" >"$1"; }

# Builds the reference history in <dir> and prints commit IDs C1..C8 as "C1=<sha>".
seed_standard() {
  local d="$1"
  git init -q "$d"
  write "$d/.permissions" $'version: 2\ngrants:\n  "@all": read\n  "etienne": admin\n# MARQUEUR-RACINE'
  write "$d/.org/admins.yaml" $'version: 1\nadmins:\n  - etienne\n# MARQUEUR-ORG'
  echo "C1=$(det_commit "$d" "init: root and .org" "Etienne Durand")"
  write "$d/company-brain/SKILL.md" "Skill Company Brain v1 MARQUEUR-SKILL-V1"
  echo "C2=$(det_commit "$d" "skill: company brain v1" "Etienne Durand")"
  write "$d/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n# MARQUEUR-RH-PERMS'
  write "$d/rh/politique-rh.md" "HR Policy v1 MARQUEUR-POLITIQUE-V1"
  echo "C3=$(det_commit "$d" "rh: HR policy v1" "Carole Petit")"
  write "$d/rh/grille-salaires.md" "Salary scale v1 MARQUEUR-SECRET-GRILLE-V1"
  echo "C4=$(det_commit "$d" "rh: salary scale MSG-CACHE-RH-SEUL" "Carole Petit")"
  write "$d/dev/choix-tech.md" "ADR v1 MARQUEUR-DEV-V1"
  echo "C5=$(det_commit "$d" "dev: tech choices v1" "Bob Leroy")"
  write "$d/dev/choix-tech.md" "ADR v2 MARQUEUR-DEV-V2"
  write "$d/rh/grille-salaires.md" "Salary scale v2 MARQUEUR-SECRET-GRILLE-V2"
  echo "C6=$(det_commit "$d" "mixed: ADR and salary scale MSG-MIXTE" "Carole Petit")"
  write "$d/rh/private/notes.md" "Private notes MARQUEUR-SECRET-PRIVE"
  echo "C7=$(det_commit "$d" "rh: private notes MSG-CACHE-PRIVE" "Carole Petit")"
  write "$d/company-brain/SKILL.md" "Skill Company Brain v2 MARQUEUR-SKILL-V2"
  echo "C8=$(det_commit "$d" "skill: company brain v2" "Etienne Durand")"
}

# Creates upstream repo <name> with the reference history and exports C1..C8.
setup_standard_upstream() { # setup_standard_upstream <name> [git|private]
  local name="$1" root="${2:-git}" src="$WORK/seed-$1" line
  reset_tick 0
  new_upstream "$root" "$name"
  seed_standard "$src" >"$WORK/seed-$name.ids"
  while IFS= read -r line; do export "${line?}"; done <"$WORK/seed-$name.ids"
  if [ "$root" = private ]; then
    git -C "$src" push -q "http://svc:jeton-de-service-amont@127.0.0.1:${UP_PORT}/private/$name.git" main
  else
    git -C "$src" push -q "$UPSTREAM/git/$name.git" main
  fi
  SEED_DIR="$src"
}

# Bulk repository (scenarios 21 and 22): same construction as scenario 11 (250 commits,
# each adding or replacing a 200,000-byte random file, ~47 MiB), split into two folders
# present from the first two commits: petit/ (1 in 10 commits, ~10% of content) and
# gros/ (the other 9, ~90%). company-brain/ changes every 10 commits.
seed_bulk() { # seed_bulk <dir>
  local d="$1" i p
  git init -q "$d"
  {
    i=1
    while [ "$i" -le 250 ]; do
      printf 'commit refs/heads/main\ncommitter Gen <gen@example.invalid> %d +0000\ndata <<FIN\nbulk %d\nFIN\n' $((1767225600 + i * 60)) "$i"
      if [ $((i % 10)) -eq 1 ]; then p="petit/f$((i % 25)).bin"; else p="gros/d$((i % 10))/f$((i % 25)).bin"; fi
      printf 'M 100644 inline %s\ndata 200000\n' "$p"
      head -c 200000 /dev/urandom; printf '\n'
      if [ $((i % 10)) -eq 0 ]; then
        printf 'M 100644 inline company-brain/SKILL.md\ndata <<FIN\nskill %d\nFIN\n' "$i"
      fi
      i=$((i + 1))
    done
  } | git -C "$d" fast-import --quiet
  git -C "$d" reset -q --hard main
}

# ---------------------------------------------------------------------------
# Clone inspection at the Git object level
# ---------------------------------------------------------------------------
# All objects present in the local repository (including unreferenced ones).
all_objects() { git -C "$1" cat-file --batch-all-objects --batch-check='%(objecttype) %(objectname) %(objectsize)'; }
# All path names present in locally stored trees.
all_tree_paths() {
  local repo="$1" t
  all_objects "$repo" | awk '$1=="tree"{print $2}' | while read -r t; do
    git -C "$repo" ls-tree "$t" | awk -F'\t' '{print $2}'
  done | sort -u
}
# Raw content of all local objects (blobs, trees, commits).
all_content() { git -C "$1" cat-file --batch-all-objects --batch 2>/dev/null | LC_ALL=C tr -d '\000'; }
count_markers() { # count_markers <repo> <regex>: number of markers found in objects
  all_content "$1" | LC_ALL=C grep -aoE "$2" | sort -u | wc -l | tr -d ' '
}
list_markers() { all_content "$1" | LC_ALL=C grep -aoE "$2" | sort -u | tr '\n' ' '; }
all_messages() { git -C "$1" log --all --format=%s; }
pack_bytes() { # total size of local packfiles, in bytes
  local s=0 f
  for f in "$1"/.git/objects/pack/*.pack; do
    [ -e "$f" ] || continue
    s=$((s + $(wc -c <"$f")))
  done
  echo "$s"
}
obj_count() { all_objects "$1" | wc -l | tr -d ' '; }

# ---------------------------------------------------------------------------
# Assertions and reporting
# ---------------------------------------------------------------------------
MUST_N=0; MUST_KO=0; OBS_N=0; OBS_KO=0
C_OK=$'\033[32m'; C_KO=$'\033[31m'; C_OBS=$'\033[36m'; C_W=$'\033[33m'; C_0=$'\033[0m'
if [ ! -t 1 ] || [ -n "${NO_COLOR:-}" ]; then C_OK=; C_KO=; C_OBS=; C_W=; C_0=; fi

scenario() { # scenario <id> <category> <description>
  SC_ID="$1"; SC_KIND="$2"; SC_DESC="$3"
  echo
  echo "=== Scenario $SC_ID [$SC_KIND] — $SC_DESC"
}
say() { echo "    $*"; }

# must <label> <expected> <actual>: MUST HOLD property (exact equality).
must() {
  MUST_N=$((MUST_N + 1))
  if [ "$2" = "$3" ]; then
    echo "  ${C_OK}[MUST HOLD] OK${C_0}     $1"
  else
    MUST_KO=$((MUST_KO + 1))
    echo "  ${C_KO}[MUST HOLD] FAIL${C_0}   $1"
    echo "      expected: $2"
    echo "      actual  : $3"
  fi
}
# obs <label> <recorded> <observed>: observed behavior compared against recorded value.
obs() {
  OBS_N=$((OBS_N + 1))
  if [ "$2" = "$3" ]; then
    echo "  ${C_OBS}[OBSERVATION] match${C_0}  $1"
    echo "      observed: $3"
  else
    OBS_KO=$((OBS_KO + 1))
    echo "  ${C_W}[OBSERVATION] DIFF${C_0}   $1"
    echo "      recorded: $2"
    echo "      observed: $3"
  fi
}

finish() {
  local status
  if [ "$MUST_KO" -gt 0 ]; then status=FAIL
  elif [ "$OBS_KO" -gt 0 ]; then status=DIFF
  else status=OK; fi
  local kind
  if [ "$MUST_N" -gt 0 ] && [ "$OBS_N" -gt 0 ]; then kind="MUST HOLD + OBS"
  elif [ "$MUST_N" -gt 0 ]; then kind="MUST HOLD"
  else kind="OBSERVATION"; fi
  if [ -n "${RESULTS_FILE:-}" ]; then
    printf '%s|%s|%s|%s|%s/%s|%s/%s\n' "$SC_ID" "$kind" "$status" "$SC_DESC" \
      $((MUST_N - MUST_KO)) "$MUST_N" $((OBS_N - OBS_KO)) "$OBS_N" >>"$RESULTS_FILE"
  fi
  echo "  -> $status (must hold: $((MUST_N - MUST_KO))/$MUST_N, matching observations: $((OBS_N - OBS_KO))/$OBS_N)"
  [ "$OWN_ENV" = 1 ] && env_down
  cleanup_work
  [ "$MUST_KO" -eq 0 ]
  exit $?
}
