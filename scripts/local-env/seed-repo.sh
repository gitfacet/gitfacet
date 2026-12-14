#!/usr/bin/env bash
# Create the deterministic three-commit manual-testing repository.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml")
WORK="$SCRIPT_DIR/.work/seed"
REMOTE=http://svc:local-upstream-token@127.0.0.1:18081/acme/company-brain.git
mkdir -p "$SCRIPT_DIR/.work"
if ! "${COMPOSE[@]}" exec -T upstream test -d /srv/private/acme/company-brain.git 2>/dev/null; then
  "${COMPOSE[@]}" exec -T upstream new-repo private acme/company-brain >/dev/null
fi
rm -rf "$WORK"
mkdir -p "$WORK"
git init -q -b main "$WORK"
git -C "$WORK" config user.name "GitFacet Local"
git -C "$WORK" config user.email "local@gitfacet.test"
mkdir -p "$WORK/.org/groups" "$WORK/public" "$WORK/dev" "$WORK/rh/direction"
cat >"$WORK/.org/identities.yaml" <<'YAML'
version: 3
identities:
  antoine:
    admin: true
    email: antoine@acme.test
    iss: https://idp:8443
    sub: id-antoine
  claire:
    email: claire@acme.test
    iss: https://idp:8443
    sub: id-claire
  bob:
    email: bob@acme.test
    iss: https://idp:8443
    sub: id-bob
  alice:
    email: alice@acme.test
    iss: https://idp:8443
    sub: id-alice
YAML
cat >"$WORK/.org/groups/dev.yaml" <<'YAML'
version: 1
members:
  - bob
YAML
cat >"$WORK/.org/groups/rh.yaml" <<'YAML'
version: 1
members:
  - claire
YAML
cat >"$WORK/.permissions" <<'YAML'
version: 2
grants:
  "@all": read
YAML
cat >"$WORK/public/welcome.md" <<'EOF2'
# Welcome
This public page is visible to every local persona.
EOF2
cat >"$WORK/public/.permissions" <<'YAML'
version: 2
grants:
  "@all": read
YAML
cat >"$WORK/dev/architecture.md" <<'EOF2'
# Architecture
The development team owns this document.
EOF2
cat >"$WORK/dev/.permissions" <<'YAML'
version: 2
inherit: false
grants:
  "@dev": write
YAML
cat >"$WORK/rh/onboarding.md" <<'EOF2'
# HR onboarding
Confidential onboarding notes.
EOF2
cat >"$WORK/rh/.permissions" <<'YAML'
version: 2
inherit: false
grants:
  "@rh": admin
  antoine: admin
YAML
cat >"$WORK/rh/direction/salaries.md" <<'EOF2'
# Salary bands
Confidential direction data.
EOF2
cat >"$WORK/rh/direction/.permissions" <<'YAML'
version: 2
inherit: false
grants:
  antoine: admin
YAML
git -C "$WORK" add . && git -C "$WORK" commit -q -m 'Initial company structure and permissions'
cat >"$WORK/dev/roadmap.md" <<'EOF2'
# Roadmap
The next local release improves the developer experience.
EOF2
cat >"$WORK/public/faq.md" <<'EOF2'
# FAQ
Use the gateway URL printed by the local environment helper.
EOF2
git -C "$WORK" add . && git -C "$WORK" commit -q -m 'Add roadmap and public FAQ'
python3 - "$WORK/dev/.permissions" <<'PY'
from pathlib import Path
p=Path(__import__('sys').argv[1])
p.write_text('version: 2\ninherit: false\ngrants:\n  "@dev": write\n  alice: read\n')
PY
git -C "$WORK" add dev/.permissions && git -C "$WORK" commit -q -m 'Grant Alice read access to development'
git -C "$WORK" remote add origin "$REMOTE"
git -C "$WORK" push -q --force origin main
"${COMPOSE[@]}" exec -T -u lighttpd upstream git -C /srv/private/acme/company-brain.git symbolic-ref HEAD refs/heads/main
"${COMPOSE[@]}" exec -T -u lighttpd upstream git -C /srv/private/acme/company-brain.git update-server-info
printf 'Seeded acme/company-brain.git at %s\n' "$(git -C "$WORK" rev-parse --short HEAD)"
