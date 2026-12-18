#!/usr/bin/env bash
# Cargo adapter for the local ACL and Core tasks, including direct npm invocations.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
export CARGO_TARGET_DIR="$root/server/target"
export CARGO_BUILD_BUILD_DIR="$CARGO_TARGET_DIR"
wrapper=${RUSTC_WRAPPER-${CARGO_BUILD_RUSTC_WRAPPER-sccache}}

# Do not hide user- or target-specific flags behind CARGO_ENCODED_RUSTFLAGS.
custom_config() {
  [[ -n ${RUSTFLAGS+x}${CARGO_ENCODED_RUSTFLAGS+x}${CARGO_BUILD_RUSTFLAGS+x} ]] && return 0
  local name dir file executable
  local -a configs
  for name in "${!CARGO_TARGET_@}"; do
    [[ $name == *_RUSTFLAGS ]] && return 0
  done
  # Cargo walks up from the invocation directory, then reads CARGO_HOME.
  configs=("${CARGO_HOME:-$HOME/.cargo}")
  dir=$root
  while [[ -n $dir ]]; do
    configs+=("$dir/.cargo")
    dir=${dir%/*}
  done
  executable=$(command -v "$wrapper")
  for dir in "${configs[@]}" /.cargo; do
    for file in "$dir/config" "$dir/config.toml"; do
      [[ -f $file ]] || continue
      if grep -Eiq 'rustflags|rustc-workspace-wrapper|incremental[[:space:]]*=[[:space:]]*true' "$file"; then return 0; fi
      if grep -i 'rustc-wrapper' "$file" | grep -Fv -e "\"$executable\"" -e '"sccache"' >/dev/null; then return 0; fi
    done
  done
  return 1
}

# Per-compile basedirs and verbatim env-deps both require sccache 0.21.
# Leave explicit wrapper, path, flag and incremental settings alone.
if [[ ${wrapper##*/} == sccache && ${CARGO_INCREMENTAL:-0} != 1 &&
      -z ${RUSTC_WORKSPACE_WRAPPER:-}${CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER:-} &&
      -z ${SCCACHE_BASEDIRS+x} &&
      $root != *:* && $root != *=* && $root != *$'\x1f'* ]] &&
   version=$("$wrapper" --version 2>/dev/null) &&
   [[ $version =~ ^sccache\ ([0-9]+)\.([0-9]+)\. ]] &&
   (( BASH_REMATCH[1] > 0 || BASH_REMATCH[2] >= 21 )) &&
   ! custom_config; then
  export RUSTC_WRAPPER="$wrapper"
  export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-8G}"
  export SCCACHE_BASEDIRS="$root"
  # Keep env! paths used at runtime checkout-specific. serde includes generated
  # Rust from OUT_DIR at compile time, so that directory can be normalized.
  export SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS="${SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS:+$SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS,}CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH,CARGO_TARGET_DIR"
  # Normalizing the key alone leaves the original worktree in debug/panic paths.
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=."
fi

exec cargo "$@"
