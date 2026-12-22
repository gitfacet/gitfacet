#!/usr/bin/env bash
# Run from any working directory. Never regenerate fixtures in place during verification.
set -euo pipefail

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
work=$(cd "$work" && pwd)
trap 'rm -rf "$work"' EXIT
vectors="$work/vectors"
toolchain=leanprover/lean4:v4.36.0
lake_cmd=(lake)
if command -v elan >/dev/null; then
  lake_cmd=(elan run "$toolchain" lake)
fi

section() { printf '\n== %s ==\n' "$1"; }

(
  cd formal/lean
  section "Lean kernel, exporter and live oracle"
  [[ $(<lean-toolchain) == "$toolchain" ]]
  "${lake_cmd[@]}" env lean --version | grep -F 'version 4.36.0,'
  "${lake_cmd[@]}" build
  test -x .lake/build/bin/eval-oracle

  section "Lean theorem dependencies"
  if grep -rnEw --exclude-dir=.lake --include='*.lean' 'sorry|admit|axiom|partial|sorryAx' .; then
    echo "Forbidden Lean declaration or proof placeholder" >&2
    exit 1
  else
    [[ $? == 1 ]] || exit 1
  fi
  "${lake_cmd[@]}" env lean AxiomCheck.lean | tee "$work/axioms"
  node --input-type=module - "$work/axioms" <<'JS'
import { readFileSync, readdirSync } from "node:fs";
import assert from "node:assert/strict";

const expected = readdirSync("GitFacet").filter(file => file.endsWith(".lean")).flatMap(file =>
  Array.from(readFileSync(`GitFacet/${file}`, "utf8").matchAll(/^theorem (\w+)/gm), m => `GitFacet.${m[1]}`));
assert.deepEqual(JSON.parse(readFileSync("lake-manifest.json", "utf8")).packages, [], "External Lean dependencies");
const allowed = new Set(["propext", "Classical.choice", "Quot.sound"]);
const checked = [];
for (const line of readFileSync(process.argv[2], "utf8").trim().split("\n")) {
  const match = /^'([^']+)' (?:does not depend on any axioms|depends on axioms: \[([^\]]*)\])$/.exec(line);
  assert.ok(match, `Unexpected Lean audit output: ${line}`);
  checked.push(match[1]);
  for (const name of match[2]?.split(", ") ?? []) assert.ok(allowed.has(name), line);
}
assert.equal(expected.length, 92, "Frozen Lean theorem count");
assert.deepEqual(checked.sort(), expected.sort(), "Incomplete Lean axiom audit");
console.log(`${checked.length} theorem dependencies verified`);
JS

  section "Canonical Lean vectors"
  "${lake_cmd[@]}" exe export-vectors "$vectors"
  diff -ru "$vectors" ../vectors
)

section "Stateright, Lean conformance and differential properties"
cargo test --locked --manifest-path formal/rust/Cargo.toml
cargo clippy --locked --manifest-path formal/rust/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path formal/rust/Cargo.toml --check

section "Production ACL, core and facet engine"
cargo test --locked --manifest-path server/Cargo.toml -p git-acl-gateway --test route_manifest_tests
cargo test --locked --manifest-path server/Cargo.toml -p acl -p gitacl-core -p gitfacet-engine

section "Web conformance, route inventory and permissions origin checks"
(cd web && node --test lib/acl.formal.test.ts lib/ci-formal.test.ts lib/merge-protection.formal.test.ts lib/route-manifest.test.ts lib/permissions-route.test.ts lib/auth-redirect.test.ts)

if [[ "${RUN_KANI:-0}" == 1 || ( "${SKIP_KANI:-0}" != 1 && -n "$(command -v cargo-kani || true)" ) ]]; then
  section "Kani bounded harnesses"
  bash formal/scripts/verify-kani.sh
fi
