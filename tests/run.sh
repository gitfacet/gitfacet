#!/usr/bin/env bash
# Point d'entrée commun des tests : banc josh (phase 0), faux fournisseur d'identité, puis banc
# de bout en bout de la passerelle Rust (server/).
# Usage : tests/run.sh   (code de sortie non nul si l'un des bancs échoue)
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

rc_phase0=0; "$HERE/phase0/run.sh" || rc_phase0=$?
rc_idp=0;    "$HERE/idp/run.sh"    || rc_idp=$?
rc_e2e=0;    "$HERE/e2e/run.sh"    || rc_e2e=$?

verdict() { [ "$1" = 0 ] && echo "OK" || echo "ÉCHEC (code $1)"; }
echo
echo "phase0 (hypothèses josh)        : $(verdict "$rc_phase0")"
echo "idp (fournisseur d'identité)    : $(verdict "$rc_idp")"
echo "e2e (passerelle Rust + josh)    : $(verdict "$rc_e2e")"

[ "$rc_phase0" = 0 ] && [ "$rc_idp" = 0 ] && [ "$rc_e2e" = 0 ]
