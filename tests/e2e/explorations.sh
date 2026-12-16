#!/usr/bin/env bash
# Native FacetEngine exploration entry point. The gateway owns materialized facets and the
# upstream is intentionally the only backing service exposed to this harness.
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
. "$HERE/lib/e2e.sh"
env_ensure
reset_depot
echo "FacetEngine exploration: direct upstream mode is active"
echo "Gateway: $GATEWAY"
echo "Repository: $GATEWAY/private/depot.git"
