#!/usr/bin/env bash
# assert-staging-runs.sh <gateway image> <web image>
# Fails unless staging currently runs exactly these images, as recorded in the staging OpenTofu
# state (output deployed_images, read back from the Railway services at the last apply).
#
# Used by cd-saas.yml before production is built or deployed. The images given are the ones
# deploy-staging deployed in this run. If smoke-staging or e2e-staging failed, rollback-staging
# re-applied the previous images; "re-run failed jobs" then re-runs the smoke and E2E jobs against
# those OLD images but not deploy-staging, whose outputs still name the NEW images. Without this
# check, production would promote images that staging no longer runs and that were never tested.
#
# Needs PG_CONN_STR (staging state backend) and an initialised infra/envs/staging (tofu init).
# TOFU overrides the tofu binary (tests). Exit 0 when staging runs both images, 1 otherwise or
# when the state cannot be read, 64 on bad usage.
set -euo pipefail
if (($# != 2)) || [[ -z $1 || -z $2 ]]; then
  echo "usage: assert-staging-runs.sh <gateway image> <web image>" >&2
  exit 64
fi
want_gw=$1 want_web=$2
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
error() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=$1::$2"; else echo "assert-staging-runs: $2" >&2; fi
  exit 1
}

# tofu's error output is kept: it says why the state could not be read.
images=$("${TOFU:-tofu}" -chdir="$root/infra/envs/staging" output -json deployed_images) ||
  error "Staging images unknown" "cannot read deployed_images from the staging state (tofu output above): refusing to deploy production."
gw=$(jq -er '.gateway | strings | select(length > 0)' <<<"$images" 2>/dev/null) ||
  error "Staging images unknown" "the staging state records no gateway image: refusing to deploy production."
web=$(jq -er '.web | strings | select(length > 0)' <<<"$images" 2>/dev/null) ||
  error "Staging images unknown" "the staging state records no web image: refusing to deploy production."

if [[ $gw != "$want_gw" || $web != "$want_web" ]]; then
  error "Staging does not run these images" "this run deployed gateway $want_gw and web $want_web to staging, but staging now runs gateway $gw and web $web (rolled back, or changed by another run). Production only promotes what staging runs and tested: push a new commit, or re-run ALL jobs of this run (gh run rerun <run id> --repo <repo>) so that deploy-staging deploys again before the tests."
fi
echo "assert-staging-runs: staging runs gateway $gw and web $web"
