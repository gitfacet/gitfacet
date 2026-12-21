#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
SERVER="$ROOT/server"
TARGET="${CARGO_TARGET_DIR:-$ROOT/formal/rust/target-kani}"
export CARGO_TARGET_DIR="$TARGET"
if [[ "${1:-}" == "--clean" ]]; then
  rm -rf "$TARGET"
elif [[ $# -ne 0 ]]; then
  echo "usage: $0 [--clean]" >&2
  exit 2
fi
mkdir -p "$TARGET"

run_package() {
  local package=$1
  echo "== cargo kani -p $package =="
  cargo kani --manifest-path "$SERVER/Cargo.toml" -p "$package" --jobs 4 --output-format terse
}

run_package acl
run_package gitacl-core
run_package gitfacet-engine
