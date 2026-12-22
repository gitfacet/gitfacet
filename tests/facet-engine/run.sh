#!/usr/bin/env bash
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
ROOT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SYNTH_MANIFEST="$ROOT_DIR/synthetic/Cargo.toml"
PROFILE=quick SEED=43914 MODE=engine-cli ENGINE_BIN="" GATEWAY_URL="" GATEWAY_STORAGE="" GATEWAY_LOG="" PROBE_COUNT="" REPEATS="" OUT="" REPORT_OUT="" GENERATE_ONLY=0 CLEANUP=0
usage() { cat <<'EOF'
Usage: run.sh [options]
  --profile quick|month|year       fixture size (default: quick)
  --seed U64                       deterministic seed (default: 43914)
  --mode engine-cli|gateway-http   benchmark path (default: engine-cli)
  --engine-bin PATH                optional FacetEngine CLI adapter
  --gateway-url URL                Git Smart HTTP remote for gateway-http
  --gateway-storage DIR           measure the gateway main.git and facets.git
  --gateway-log PATH              gateway log captured during gateway-http
  --probe-count N                 security probe budget
  --repeats N                     samples per persona (K pushes still have at least three)
  --out DIR                        generated fixture directory
  --report-out PATH                JSON report path (Markdown is next to it)
  --generate-only                  generate and verify the Git fixture only
  --cleanup                        remove the output directory
EOF
}
while (($#)); do
  case "$1" in
    --profile) PROFILE=$2; shift 2;; --seed) SEED=$2; shift 2;; --mode) MODE=$2; shift 2;;
    --engine-bin) ENGINE_BIN=$2; shift 2;; --gateway-url) GATEWAY_URL=$2; shift 2;; --out) OUT=$2; shift 2;;
    --gateway-storage) GATEWAY_STORAGE=$2; shift 2;;
    --gateway-log) GATEWAY_LOG=$2; shift 2;; --probe-count) PROBE_COUNT=$2; shift 2;; --repeats) REPEATS=$2; shift 2;;
    --report-out) REPORT_OUT=$2; shift 2;; --generate-only) GENERATE_ONLY=1; shift;; --cleanup) CLEANUP=1; shift;;
    -h|--help) usage; exit 0;; *) echo "unknown option: $1" >&2; usage >&2; exit 2;;
  esac
done
case "$PROFILE" in quick|month|year);; *) echo "invalid profile" >&2; exit 2;; esac
case "$MODE" in engine-cli|gateway-http);; *) echo "invalid mode" >&2; exit 2;; esac
AUTO_OUT=0
if [[ -z "$OUT" ]]; then OUT=$(mktemp -d "${TMPDIR:-/tmp}/facet-engine.XXXXXX"); AUTO_OUT=1; else mkdir -p "$OUT"; fi
OUT=$(cd "$OUT" && pwd)
cleanup() { if ((CLEANUP || AUTO_OUT)); then rm -rf "$OUT"; fi; }
trap cleanup EXIT

echo "Generating deterministic fixture profile=$PROFILE seed=$SEED in $OUT" >&2
cargo run --quiet --manifest-path "$SYNTH_MANIFEST" -- --out "$OUT" --profile "$PROFILE" --seed "$SEED"
test -d "$OUT/repo.git"; test -s "$OUT/manifest.json"
git --git-dir="$OUT/repo.git" rev-parse --verify main >/dev/null
git --git-dir="$OUT/repo.git" show main:.org/identities.yaml | grep -q '^version: 3$'
git --git-dir="$OUT/repo.git" show main:.org/identities.yaml | grep -q '^identities:$'
commits=$(git --git-dir="$OUT/repo.git" rev-list --count main)
persons=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["persons"])' "$OUT/manifest.json")
facets=$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["facets"]))' "$OUT/manifest.json")
echo "Verified Git fixture commits=$commits persons=$persons facets=$facets" >&2
if ((GENERATE_ONLY)); then exit 0; fi
if [[ -z "$REPORT_OUT" ]]; then REPORT_OUT="$OUT/benchmark.json"; fi
bench_args=(--out "$OUT" --profile "$PROFILE" --mode "$MODE" --report-out "$REPORT_OUT")
[[ -n "$ENGINE_BIN" ]] && bench_args+=(--engine-bin "$ENGINE_BIN")
[[ -n "$GATEWAY_URL" ]] && bench_args+=(--gateway-url "$GATEWAY_URL")
[[ -n "$GATEWAY_STORAGE" ]] && bench_args+=(--gateway-storage "$GATEWAY_STORAGE")
[[ -n "$GATEWAY_LOG" ]] && bench_args+=(--gateway-log "$GATEWAY_LOG")
[[ -n "$PROBE_COUNT" ]] && bench_args+=(--probe-count "$PROBE_COUNT")
[[ -n "$REPEATS" ]] && bench_args+=(--repeats "$REPEATS")
PYTHONDONTWRITEBYTECODE=1 python3 "$ROOT_DIR/bench.py" "${bench_args[@]}"
