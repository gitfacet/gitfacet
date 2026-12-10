#!/usr/bin/env bash
# Common test entry point: josh suite (phase 0), mock identity provider, then Rust gateway E2E
# suite (server/).
# Usage: tests/run.sh   (non-zero exit code if any suite fails)
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

rc_phase0=0; "$HERE/phase0/run.sh" || rc_phase0=$?
rc_idp=0;    "$HERE/idp/run.sh"    || rc_idp=$?
rc_e2e=0;    "$HERE/e2e/run.sh"    || rc_e2e=$?

verdict() { [ "$1" = 0 ] && echo "OK" || echo "FAIL (exit code $1)"; }
echo
echo "phase0 (josh assumptions)       : $(verdict "$rc_phase0")"
echo "idp (identity provider)         : $(verdict "$rc_idp")"
echo "e2e (Rust gateway + josh)       : $(verdict "$rc_e2e")"

[ "$rc_phase0" = 0 ] && [ "$rc_idp" = 0 ] && [ "$rc_e2e" = 0 ]
