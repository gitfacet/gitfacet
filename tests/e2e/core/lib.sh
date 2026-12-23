# shellcheck shell=bash
# Core E2E suite (tests/e2e/SCENARIOS.md): git client -> Rust gateway (IDENTITY_PROVIDER=dev,
# run on host) -> hardened FacetEngine (Docker) -> local upstream Git server (Docker).
# Dual oracle: client side (exit code, refusal line, received files & objects) and upstream side
# (HEAD, branches, linear history, contents, hidden trees unchanged).
# Compatible with bash 3.2 (macOS).

CORE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
E2E_DIR="$(cd "$CORE_DIR/.." && pwd)"
REPO_ROOT="$(cd "$E2E_DIR/../.." && pwd)"
PHASE0_DIR="$E2E_DIR/../phase0"
PROJECT="${GITACL_CORE_PROJECT:-gitacl-core}"
WORK="${CORE_WORK:-$E2E_DIR/.work/core}"
REPO_PATH=/srv/private/depot.git
SVC_AUTH="svc:jeton-de-service-amont"
# shellcheck disable=SC1091
. "$E2E_DIR/lib/work_marker.sh"
case "$WORK" in
  "$E2E_DIR/.work"|"$E2E_DIR/.work"/*) ensure_e2e_work_marker "$E2E_DIR/.work" ;;
esac
mkdir -p "$WORK"
if [ -d "$HOME/.cargo/bin" ]; then PATH="$HOME/.cargo/bin:$PATH"; export PATH; fi

# Isolated git client: no host configuration.
export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL="$WORK/gitconfig"
# A failed clone directory is not a repository: git must never walk up to the project repo
# (otherwise `commit` would commit working tree files there).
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

compose() {
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain docker compose -p "$PROJECT" \
    --env-file "$PHASE0_DIR/versions.env" --env-file "$E2E_DIR/versions.env" \
    -f "$E2E_DIR/compose.yaml" -f "$E2E_DIR/compose.dev.yaml" "$@"
}

upstream_port() { compose port upstream 80 | sed -nE 's/.*:([0-9]+)$/\1/p'; }

# ---------------------------------------------------------------------------
# Upstream (direct access, bypassing facet-engine: simulates "a commit written upstream").
# ---------------------------------------------------------------------------
up_exec() { compose exec -T -u lighttpd upstream "$@"; }
up_git() { up_exec git -C "$REPO_PATH" "$@"; }
up_head() { up_git rev-parse refs/heads/main 2>/dev/null | tr -d '\r'; }
up_tree() { up_git rev-parse "main:$1" 2>/dev/null | tr -d '\r'; }
up_show() { up_git show "main:$1" 2>/dev/null; }
up_has() { up_git cat-file -e "main:$1" 2>/dev/null; }
absent() { ! up_has "$1"; }
# Reads the whole file: with pipefail, `grep -q` would close the pipe early and fail the pipeline.
up_contains() { up_show "$1" | grep -- "$2" >/dev/null; }
up_refs() { up_git for-each-ref --format='%(refname)' | tr -d '\r' | sed '/^$/d'; }
up_count() { up_git rev-list --count main | tr -d '\r'; }
up_merges() { up_git rev-list --merges main | tr -d '\r' | sed '/^$/d'; }
up_parent() { up_git rev-parse "main^" | tr -d '\r'; }

# Writes a commit directly into upstream: up_change <message> <shell script run in a working copy of main>.
up_change() {
  local msg="$1" script="$2"
  up_exec sh -c "set -e; rm -rf /tmp/w; git clone -q $REPO_PATH /tmp/w; cd /tmp/w;
    git config user.name setup; git config user.email setup@example.test;
    $script
    git add -A; git commit -q -m '$msg'; git push -q origin HEAD:main; cd /; rm -rf /tmp/w" >/dev/null
}

# Reference dataset: built once (fixed timestamps -> stable commit SHAs), reloaded by recreating
# the upstream repo (Git bundle piped via docker exec stdin).
write() { mkdir -p "$(dirname "$1")"; printf '%s\n' "$2" >"$1"; }
seed_build() { # seed_build <dir> <root .permissions> <@all line for rh/.permissions>
  local d="$1" root="$2" rh_all="$3"
  rm -rf "$d"; git init -q "$d"
  write "$d/.org/identities.yaml" $'version: 3\nidentities:\n  alice:\n    sub: user_alice\n  antoine:\n    sub: user_antoine\n  bob:\n    sub: user_bob\n  carole:\n    sub: user_carole\n  claire:\n    sub: user_claire\n  etienne:\n    sub: user_etienne\n  julien:\n    sub: user_julien\n  prestataire:\n    sub: user_prestataire'
  write "$d/.org/groups/dev.yaml" $'version: 1\nmembers:\n  - alice\n  - bob\n  - prestataire'
  write "$d/.org/groups/rh.yaml" $'version: 1\nmembers:\n  - carole\n  - claire'
  write "$d/.org/groups/rh-directors.yaml" $'version: 1\nmembers:\n  - carole'
  write "$d/.org/groups/managers.yaml" $'version: 1\nmembers:\n  - alice\n  - julien'
  write "$d/.permissions" "$root"
  write "$d/README.md" "Reference repository MARQUEUR-README"
  write "$d/company-brain/.permissions" $'version: 2\ninherit: true\ngrants:\n  "@dev": write'
  write "$d/company-brain/SKILL.md" "Skill MARQUEUR-SKILL"
  write "$d/dev/.permissions" $'version: 2\ninherit: true\ngrants:\n  "@dev": write\n  alice: admin'
  write "$d/dev/choix-tech.md" "Tech choices MARQUEUR-CHOIX"
  write "$d/dev/notes.md" "Dev notes MARQUEUR-DEV-NOTES"
  write "$d/dev/sous-dossier/guide.md" "Guide MARQUEUR-GUIDE"
  write "$d/dev/archives/.permissions" $'version: 2\ninherit: true\ngrants:\n  bob: read'
  write "$d/dev/archives/2025.md" "Dev archives MARQUEUR-DEV-ARCH"
  write "$d/rh/.permissions" "version: 2"$'\ninherit: true\ngrants:'"$rh_all"$'\n  "@rh": write\n  "@rh-directors": admin'
  write "$d/rh/politique-rh.md" "HR policy MARQUEUR-POLITIQUE"
  write "$d/rh/note-interne.md" "Internal note MARQUEUR-NOTE-INTERNE"
  write "$d/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin'
  write "$d/rh/direction/grille-salaires.md" "Salary grid MARQUEUR-SECRET-GRILLE"
  write "$d/rh/direction/annonce-publique/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@managers": read\n  "@rh-directors": admin'
  write "$d/rh/direction/annonce-publique/communique.md" "Announcement MARQUEUR-COMMUNIQUE"
  write "$d/rh/archives/2025.md" "HR archives MARQUEUR-RH-ARCH"
  write "$d/rh/archives/confidentiel/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin'
  write "$d/rh/archives/confidentiel/audit.md" "Audit MARQUEUR-SECRET-AUDIT"
  write "$d/users/alice/.permissions" $'version: 2\ninherit: false\ngrants:\n  alice: admin'
  write "$d/users/alice/notes.md" "Alice notes MARQUEUR-ALICE"
  write "$d/users/bob/.permissions" $'version: 2\ninherit: false\ngrants:\n  bob: admin'
  write "$d/users/bob/notes.md" "Bob notes MARQUEUR-BOB"
  write "$d/juridique/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@managers": read\n  etienne: admin'
  write "$d/juridique/statuts.md" "Bylaws MARQUEUR-STATUTS"
  git -C "$d" add -A
  GIT_AUTHOR_DATE='2026-01-01T09:00:00Z' GIT_COMMITTER_DATE='2026-01-01T09:00:00Z' \
    git -C "$d" -c user.name=Etienne -c user.email=etienne@example.test commit -q -m "init: reference dataset"
  git -C "$d" bundle create "$d.bundle" main >/dev/null 2>&1
}
# Repository admins (ADR-019) are antoine and etienne, granted `admin` in the root .permissions in
# both variants; they see nothing inside a closed folder (`inherit: false`) that doesn't grant them.
# "without @all" variant: SCENARIOS.md (§2.3) expects `-` on `rh/` for prestataire and an empty
# view (403) for fantome; `@all: read` is therefore removed from rh/.permissions as well as root.
seed_all() {
  seed_build "$WORK/seed" $'version: 2\ngrants:\n  "@all": read\n  antoine: admin\n  etienne: admin' $'\n  "@all": read'
  seed_build "$WORK/seed-sans-all" $'version: 2\ngrants:\n  antoine: admin\n  etienne: admin' ""
}
# reset_depot [sans-all]: reset upstream to reference dataset (or its no-@all variant).
reset_depot() {
  local bundle="$WORK/seed.bundle"
  [ "${1:-}" = sans-all ] && bundle="$WORK/seed-sans-all.bundle"
  up_exec new-repo private depot >/dev/null 2>&1 || compose exec -T upstream new-repo private depot
  up_exec sh -c "cat >/tmp/seed.bundle && git -C $REPO_PATH fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" <"$bundle"
  BASE="$(up_head)"
  snap_trees
  facet_engine_maintenance
}
# too small with 32 entries"); its built-in maintenance (--gc) is too infrequent for a suite that
# writes dozens of times per minute. Between scenarios we repack its packs, keeping unreferenced
# objects (-k) because facet-engine caches filtered trees not pointed to by any ref.
facet_engine_maintenance() {
  # Native FacetEngine keeps materialized repositories under each gateway state directory.
  # ReaderGuard permits a full `repack -Adl` while readers are active, with no pack ceiling.
  local state repo
  for state in "$WORK"/state-*; do
    [ -d "$state" ] || continue
    while IFS= read -r repo; do
      git -C "$repo" repack -Adl -q >/dev/null 2>&1 || true
    done < <(find "$state" -type d -name '*.git' 2>/dev/null)
  done
}

# ---------------------------------------------------------------------------
# Gateways (on host): main, 1 MiB file limit (X12), pause relay (X15).
# ---------------------------------------------------------------------------
# fsck_store <container> <repository> <log file>: `git fsck` also fails when a maintenance pass
# deletes objects while it reads them. A failure counts as damage only if the store did not change
# from the start of the attempt to a few seconds after its end. Otherwise it tries again.
fsck_store() {
  local rc before after started="$SECONDS"
  before="$(store_state "$1" "$2")"
  while true; do
    rc=0
    docker exec "$1" git --git-dir="$2" fsck --full --no-dangling --no-progress >"$3" 2>&1 || rc=$?
    [ "$rc" -ne 0 ] || return 0
    sleep "${FSCK_RETRY_SECS:-5}"
    after="$(store_state "$1" "$2")"
    [ "$after" != "$before" ] || return "$rc"
    echo "fsck failed while $2 was changing: $(head -n 3 "$3")" >&2
    if [ "$((SECONDS - started))" -ge "${FSCK_DEADLINE_SECS:-900}" ]; then
      echo "the store never stayed unchanged during a fsck attempt" >>"$3"
      return "$rc"
    fi
    before="$after"
  done
}

# Pack files and common index (a rewritten file has a new inode), and number of loose objects, in
# the store and in the stores it borrows objects from (facets.git reads those of main.git).
store_state() {
  docker exec "$1" sh -c '
    counts="$(git --git-dir="$1" count-objects -v)"
    echo "$counts"
    stat -c "%i %n" "$1"/objects/pack/*
    echo "$counts" | sed -n "s/^alternate: //p" | while IFS= read -r objects; do
      stat -c "%i %n" "$objects"/pack/*
      GIT_OBJECT_DIRECTORY="$objects" git --git-dir="$1" count-objects
    done' _ "$2" 2>/dev/null || :
}

free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
# Host processes (gateways, pause relay) are also listed in $WORK/host.pids, so that run-core.sh
# can stop those of a parallel worker killed before its own clean-up (core_down) could run.
GW_PIDS=""
# start_gateway <name> <facet-engine url> [extra env vars...]: port in GW_STARTED_PORT. Never call it in a
# command substitution: the gateway's PID would be added to GW_PIDS in that subshell only, so
# core_down would not stop it and it would outlive the suite.
GW_STARTED_PORT=""
start_gateway() {
  local name="$1" upstream_url="$2" port state
  GW_STARTED_PORT=""
  shift 2
  port="$(free_port)"; state="$WORK/state-$name"
  rm -rf "$state"; mkdir -p "$state"
  env IDENTITY_PROVIDER=dev UPSTREAM_BACKEND=local-git GITACL_LISTEN="127.0.0.1:$port" GITACL_CACHE_DIR="$state" GITACL_UPSTREAM_URL="$upstream_url" \
        GITACL_REPO=private/depot GITACL_STATE_DIR="$state" \
    GITACL_UPSTREAM_USER=svc GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
    RUST_LOG="${RUST_LOG:-info}" NO_COLOR=1 "$@" \
    "$REPO_ROOT/server/target/debug/git-acl-gateway" >"$WORK/gateway-$name.log" 2>&1 &
  GW_PIDS="$GW_PIDS $!"
  printf '%s\n' "$!" >>"$WORK/host.pids"
  local i
  for i in $(seq 1 150); do
    if curl -fs -o /dev/null "http://127.0.0.1:$port/ready"; then
      GW_STARTED_PORT="$port"; return 0
    fi
    sleep 0.2
  done
  echo "gateway $name not ready:" >&2; tail -20 "$WORK/gateway-$name.log" >&2
  return 1
}
stop_gateways() {
  local p
  for p in $GW_PIDS; do kill "$p" 2>/dev/null; done
  for p in $GW_PIDS; do wait "$p" 2>/dev/null; done
  GW_PIDS=""
}

core_up() {
  : >"$WORK/host.pids"
  echo "Building gateway…"
  (cd "$REPO_ROOT/server" && cargo build -q -p git-acl-gateway) || return 1
  echo "Starting FacetEngine and upstream ($PROJECT)…"
  compose up -d --build --quiet-pull upstream >"$WORK/compose-up.log" 2>&1 || {
    cat "$WORK/compose-up.log" >&2; return 1; }
  FACET_ENGINE="http://127.0.0.1:$(upstream_port)"
  seed_all
  reset_depot
  start_gateway main "$FACET_ENGINE" || return 1
  GW_PORT="$GW_STARTED_PORT"
  start_gateway small "$FACET_ENGINE" GITACL_MAX_FILE_BYTES=1048576 || return 1
  GW_SMALL_PORT="$GW_STARTED_PORT"
  URL="http://127.0.0.1:$GW_PORT/private/depot.git"
  URL_SMALL="http://127.0.0.1:$GW_SMALL_PORT/private/depot.git"
  GW="http://127.0.0.1:$GW_PORT"
}
core_down() {
  stop_gateways
  [ -n "${PAUSE_PID:-}" ] && kill "$PAUSE_PID" 2>/dev/null
  if [ -z "${KEEP:-}" ]; then compose down -v -t 3 >/dev/null 2>&1; fi
}

# ---------------------------------------------------------------------------
# Git client helpers.
# ---------------------------------------------------------------------------
RC=0; OUT=""
# g <identity|anon> <git args…>: OUT = combined output, RC = exit code.
g() {
  local user="$1"; shift
  local opts=(-c credential.helper=)
  if [ "$user" != anon ]; then
    opts+=(-c "http.extraHeader=Authorization: Basic $(printf '%s:%s' "$user" "$user" | base64 | tr -d '\r\n')")
  fi
  OUT="$(git "${opts[@]}" "$@" 2>&1)"; RC=$?
  return $RC
}
D() { echo "$WORK/c/$SC/$1"; }
clone() { # clone <identity> <dir name> [url]
  local dir; dir="$(D "$2")"; rm -rf "$dir"; mkdir -p "$(dirname "$dir")"
  g "$1" clone -q "${3:-$URL}" "$dir"
  # Identity the gateway records for a `dev` identity: commit ids survive the push.
  git -C "$dir" config user.name "$1" 2>/dev/null
  git -C "$dir" config user.email "$1@users.noreply.gitfacet.com" 2>/dev/null
  return $RC
}
# put <dir> <path> <content>: writes a file inside a clone.
put() { mkdir -p "$(dirname "$(D "$1")/$2")"; printf '%s\n' "$3" >"$(D "$1")/$2"; }
commit() { # commit <dir> <message>
  git -C "$(D "$1")" add -A && git -C "$(D "$1")" commit -q -m "$2" >/dev/null
}
push() { # push <identity> <dir> [push args…]
  local user="$1" dir; dir="$(D "$2")"; shift 2
  if [ $# -eq 0 ]; then set -- origin HEAD:main; fi
  g "$user" -C "$dir" push "$@"
}
# gi <identity> <dir> <git args…>: authenticated git command inside a clone.
gi() { local user="$1" dir; dir="$(D "$2")"; shift 2; g "$user" -C "$dir" "$@"; }
files() { git -C "$(D "$1")" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//'; }

# ---------------------------------------------------------------------------
# Assertions (dual oracle).
# ---------------------------------------------------------------------------
FAILS=0; CHECKS=0; SC_FAILS=0
ok() { CHECKS=$((CHECKS + 1)); }
ko() {
  CHECKS=$((CHECKS + 1)); FAILS=$((FAILS + 1)); SC_FAILS=$((SC_FAILS + 1))
  echo "    FAIL: $1" >&2
  [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/      | /' | head -15 >&2
  return 0
}
check() { # check <label> <command…>
  local label="$1"; shift
  if "$@"; then ok; else ko "$label"; fi
}
# legacy_fr <English expectation>: the same refusal as printed by gateways built before the
# server/CLI English translation ("refusé : <path> : <code> : <message>"). Lets these assertions
# pass against both builds; drop it once every supported gateway prints English refusals.
legacy_fr() {
  printf '%s' "$1" | sed -E \
    -e 's/git-acl: denied: /git-acl: refusé : /' \
    -e 's/^denied: /refusé : /' \
    -e 's/: unauthorized: write not allowed on this path/ : non-autorise : écriture non autorisée sur ce chemin/' \
    -e 's/: unauthorized$/ : non-autorise/' \
    -e 's/: format: reserved name/ : format : nom réservé/' \
    -e 's/: format: ambiguous name/ : format : nom ambigu/' \
    -e 's/: format: symlinks and submodules are not allowed/ : format : liens symboliques et sous-modules refusés/' \
    -e 's/: format:/ : format :/' \
    -e 's/: format$/ : format/' \
    -e 's/: different-readers: split this commit by folder/ : lecteurs-differents : séparez ce commit par dossier/' \
    -e 's/: different-readers$/ : lecteurs-differents/' \
    -e 's/^different-readers$/lecteurs-differents/' \
    -e 's/: branch: only the main branch is accepted/ : branche : seule la branche main est acceptée/' \
    -e 's/: branch$/ : branche/' \
    -e 's/: fast-forward: run gfct sync and push again \(shallow clone: git pull --rebase\)/ : avance-rapide : faites git pull --rebase puis poussez à nouveau/' \
    -e 's/: fast-forward$/ : avance-rapide/' \
    -e 's/^fast-forward$/avance-rapide/' \
    -e 's/: merge: redo your work with git pull --rebase/ : fusion : refaites votre travail avec git pull --rebase/' \
    -e 's/: upstream$/ : amont/' \
    -e 's/: file-too-large$/ : fichier-trop-gros/' \
    -e 's/^file-too-large$/fichier-trop-gros/' \
    -e 's/^rate-limit$/trop-de-pushs/' \
    -e 's/: push-too-large$/ : push-trop-gros/' \
    -e 's/^push-too-large$/push-trop-gros/'
}
# out_has <text>: OUT contains <text>, in English or in its legacy French form.
out_has() {
  local fr; fr="$(legacy_fr "$1")"
  case "$OUT" in *"$1"* | *"$fr"*) return 0 ;; *) return 1 ;; esac
}
expect_rc0() { if [ "$RC" -eq 0 ]; then ok; else ko "$1: expected success (rc=$RC)" "$OUT"; fi; }
expect_rcfail() { if [ "$RC" -ne 0 ]; then ok; else ko "$1: expected failure" "$OUT"; fi; }
expect_out() { if out_has "$2"; then ok; else ko "$1: output missing '$2'" "$OUT"; fi; }
expect_no_out() { if out_has "$2"; then ko "$1: leaked '$2'" "$OUT"; else ok; fi; }

# Hidden or sensitive trees, snapshotted after each reset.
TREES="rh/direction rh/direction/annonce-publique rh/archives/confidentiel users/alice users/bob juridique .org dev company-brain rh"
snap_trees() {
  local t; SNAP=""
  for t in $TREES; do SNAP="$SNAP $t=$(up_tree "$t")"; done
}
# trees_unchanged [modified trees to ignore…]
trees_unchanged() {
  local kv t h skip ok_all=0
  for kv in $SNAP; do
    t="${kv%%=*}"; h="${kv#*=}"
    skip=0
    for s in "$@"; do case "$t" in "$s"|"$s"/*) skip=1 ;; esac; case "$s" in "$t"/*) skip=1 ;; esac; done
    [ "$skip" = 1 ] && continue
    if [ "$(up_tree "$t")" != "$h" ]; then ko "upstream tree $t modified"; ok_all=1; fi
  done
  [ "$ok_all" = 0 ] && ok
}
only_main() {
  local refs; refs="$(up_refs)"
  if [ "$refs" = "refs/heads/main" ]; then ok; else ko "upstream: unexpected refs" "$refs"; fi
}
linear() { if [ -z "$(up_merges)" ]; then ok; else ko "upstream: merge commit found"; fi; }

# refused <label> <expected pattern "<path>: <code>"> [names that must not leak…]
# After a push: client refusal and upstream strictly untouched.
refused() {
  local label="$1" want="$2"; shift 2
  expect_rcfail "$label"
  expect_out "$label" "remote: git-acl: denied: $want"
  local n
  for n in "$@"; do expect_no_out "$label" "$n"; done
  if [ "$(up_head)" = "$BASE" ]; then ok; else ko "$label: upstream HEAD changed"; fi
  only_main
  trees_unchanged
}
# accepted <label> <identity> <dir> <commit count> [modified trees…]
accepted() {
  local label="$1" user="$2" dir="$3" n="$4"; shift 4
  expect_rc0 "$label"
  local now; now="$(up_head)"
  if [ "$(up_git rev-list --count "$BASE..$now" | tr -d '\r')" = "$n" ]; then ok
  else ko "$label: expected $n commit(s) upstream, found $(up_git rev-list --count "$BASE..$now" | tr -d '\r')"; fi
  only_main; linear
  trees_unchanged "$@"
  (cd "$(D "$dir")" && g "$user" fetch -q origin && [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ])
  if [ $? -eq 0 ]; then ok; else ko "$label: diverged after fetch" "$OUT"; fi
  BASE="$now"; snap_trees
}
# sees <dir> <present paths…> -- <absent paths or forbidden markers…>
# Here-strings, not pipes: `grep -q` exits on the first match, and with `pipefail` the writer killed
# by SIGPIPE turns that match into a miss, which would hide a leak.
sees() {
  local dir; dir="$(D "$1")"; shift
  local list objs; list="$(git -C "$dir" ls-tree -r --name-only HEAD 2>/dev/null)"
  objs="$(git -C "$dir" rev-list --all --objects 2>/dev/null; git -C "$dir" log --all --format='%B' 2>/dev/null)"
  local mode=in p
  for p in "$@"; do
    if [ "$p" = "--" ]; then mode=out; continue; fi
    if [ $mode = in ]; then
      if grep -Fxq -- "$p" <<<"$list"; then ok; else ko "$dir: $p missing from clone" "$list"; fi
    else
      if grep -Fq -- "$p" <<<"$list" || grep -Fq -- "$p" <<<"$objs" \
        || git -C "$dir" grep -q -F -- "$p" $(git -C "$dir" rev-list --all 2>/dev/null) 2>/dev/null; then
        ko "$dir: '$p' present (tree, objects, history, or content)"
      else ok; fi
    fi
  done
}
http_code() { # http_code <identity|anon> <path>: HTTP status of GET on gateway
  local auth=()
  [ "$1" != anon ] && auth=(-H "Authorization: Basic $(printf '%s:%s' "$1" "$1" | base64 | tr -d '\r\n')")
  curl -s -o /dev/null -w '%{http_code}' "${auth[@]}" "$GW$2"
}

# Adds a file via git plumbing (case variants on case-insensitive disks, symlinks, submodules):
# blob_add <dir> <path> <content> [mode] [sha].
blob_add() {
  local dir sha; dir="$(D "$1")"
  sha="${5:-$(printf '%s\n' "$3" | git -C "$dir" hash-object -w --stdin)}"
  git -C "$dir" update-index --add --cacheinfo "${4:-100644},$sha,$2"
}
commit_index() { git -C "$(D "$1")" commit -q -m "$2" >/dev/null; }
# fresh <dir>: reset clone back to origin/main (after a refusal).
fresh() { git -C "$(D "$1")" reset -q --hard origin/main; git -C "$(D "$1")" clean -qfdx; }
refusal_lines() { printf '%s\n' "$OUT" | grep -cE 'git-acl: (denied:|refusé :)'; }
# rebase <identity> <dir>: git pull --rebase (conflicts resolved keeping local work).
rebase() { gi "$1" "$2" pull -q --rebase -X theirs origin main; }

# Pause relay in front of upstream (X15/X16) and gateway using it as GITACL_UPSTREAM_URL.
start_pause_gateway() {
  : >"$WORK/pause-hook"
  rm -f "$WORK/pause-port"
  python3 "$CORE_DIR/receive-pause.py" "http://127.0.0.1:$(upstream_port)" "$WORK/pause-port" "$WORK/pause-hook" 2>"$WORK/pause.log" &
  PAUSE_PID=$!
  printf '%s\n' "$PAUSE_PID" >>"$WORK/host.pids"
  local i
  for i in $(seq 1 50); do [ -s "$WORK/pause-port" ] && break; sleep 0.1; done
  start_gateway pause "$FACET_ENGINE" GITACL_UPSTREAM_URL="http://127.0.0.1:$(cat "$WORK/pause-port")" || return 1
  GW_PAUSE_PORT="$GW_STARTED_PORT"
  URL_PAUSE="http://127.0.0.1:$GW_PAUSE_PORT/private/depot.git"
}
