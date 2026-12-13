# shellcheck shell=bash
# Opt-in marker for external/host worktree cleanup tools; in-repo cleanup uses tests/e2e/run.sh down.
ensure_e2e_work_marker() {
  local work_root="$1"
  mkdir -p "$work_root"
  if [ ! -f "$work_root/.storage-generated" ]; then
    printf 'version=1\ngenerator=tests/e2e/lib/work_marker.sh\n' > "$work_root/.storage-generated"
  fi
}
