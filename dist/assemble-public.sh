#!/bin/sh
# Assembles the open-source tree for the public repository gitfacet/gitfacet-server: server
# core (acl, core, gateway), the six OSS modules, the gfct CLI, and Docker/Railway packaging.
# Nothing else leaves this repository: the list below is a strict allowlist.
#
# Usage:
#   dist/assemble-public.sh [--with-governance] [OUT_DIR]   (default: /tmp/gitfacet-server-public)
#   dist/assemble-public.sh --tree-hash DIR                 (hash of an already assembled tree)
#
# By default, OUT_DIR NEVER contains `.github/`: the public repo's workflows live there and
# are modified only by humans. `--with-governance` adds them (dist/public-repo/.github),
# for initial bootstrap of the public repo or for a test, never for the sync PR.
#
# PUBLIC_MANIFEST.json carries `oss_tree_sha256`: hash of every file in the tree (path,
# executable bit, content), excluding PUBLIC_MANIFEST.json and `.github/`. Two assemblies of
# the same OSS code produce the same hash, regardless of `source_commit`.
#
# Required tools: git, tar, sed, python3 (stdlib). Neither cargo nor network access.
#
# server/Cargo.lock: copied from this repo without private packages or dependencies only they
# pulled in. Known limitation: an optional feature of a shared crate enabled only by a private
# package would stay listed; `cargo --locked` in tests/ci/verify-public-export.sh (CI gate)
# would reject it loudly, never silently.
set -eu

PUBLIC_REPOSITORY="gitfacet/gitfacet-server"
PUBLIC_IMAGE="ghcr.io/gitfacet/gitfacet-server"

# Allowlist: only these paths (Git-tracked files only) are exported.
OSS_SERVER_MEMBERS="
crates/acl
crates/core
crates/gateway
modules/identity-dev
modules/identity-oidc
modules/tenant-single
modules/upstream-github
modules/upstream-local-git
crates/facet-engine
"
# Files outside cli/ required by `cargo test` in the CLI (mock identity provider, fake
# browser), kept at the same relative path.
CLI_TEST_HELPERS="
tests/e2e/oidc/mock-idp.py
tests/e2e/live/fake-browser.sh
"

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd)

usage() {
  printf 'usage: %s [--with-governance] [OUT_DIR]\n       %s --tree-hash DIR\n' "$0" "$0" >&2
  exit 2
}

# Deterministic hash of an assembled tree (see header).
tree_hash() {
  python3 - "$1" <<'PY'
import hashlib, os, stat, sys

root = sys.argv[1]
lines = []
for base, dirs, files in os.walk(root):
    rel_base = os.path.relpath(base, root)
    if rel_base == ".":
        dirs[:] = [d for d in dirs if d not in (".git", ".github")]
    for name in files:
        rel = name if rel_base == "." else rel_base.replace(os.sep, "/") + "/" + name
        if rel == "PUBLIC_MANIFEST.json":
            continue
        path = os.path.join(base, name)
        st = os.lstat(path)
        if not stat.S_ISREG(st.st_mode):
            sys.exit(f"assemble-public.sh: non-regular file in tree: {rel}")
        mode = "100755" if st.st_mode & 0o100 else "100644"
        with open(path, "rb") as f:
            digest = hashlib.sha256(f.read()).hexdigest()
        lines.append((rel.encode("utf-8"), f"{digest}  {mode}  {rel}\n".encode("utf-8")))
lines.sort(key=lambda t: t[0])
print(hashlib.sha256(b"".join(l for _, l in lines)).hexdigest())
PY
}

with_governance=0
out_dir=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --with-governance) with_governance=1 ;;
    --tree-hash)
      [ "$#" -eq 2 ] || usage
      [ -d "$2" ] || { printf 'assemble-public.sh: directory not found: %s\n' "$2" >&2; exit 2; }
      tree_hash "$2"
      exit 0
      ;;
    -h | --help) usage ;;
    -*) usage ;;
    *)
      [ -z "$out_dir" ] || usage
      out_dir=$1
      ;;
  esac
  shift
done

if [ -z "$out_dir" ]; then
  out_dir=/tmp/gitfacet-server-public
fi
case "$out_dir" in
  /*) ;;
  *) out_dir="$(pwd)/$out_dir" ;;
esac
out_dir=${out_dir%/}

# Guardrails: never /, never the repo or its parents, and never an existing directory that is
# not a previous export (it would be wiped).
case "$repo_root/" in
  "$out_dir"/*)
    printf 'assemble-public.sh: invalid output directory: %s\n' "$out_dir" >&2
    exit 2
    ;;
esac
if [ -z "$out_dir" ]; then
  printf 'assemble-public.sh: invalid output directory: /\n' >&2
  exit 2
fi
if [ -e "$out_dir" ]; then
  if [ ! -d "$out_dir" ]; then
    printf "assemble-public.sh: %s exists and is not a directory\n" "$out_dir" >&2
    exit 2
  fi
  if [ -n "$(ls -A "$out_dir")" ] && [ ! -f "$out_dir/PUBLIC_MANIFEST.json" ]; then
    printf "assemble-public.sh: %s is non-empty and not a previous export: refusing to wipe\n" "$out_dir" >&2
    exit 2
  fi
fi

for tool in git tar sed python3; do
  command -v "$tool" >/dev/null 2>&1 || { printf 'assemble-public.sh: required tool missing: %s\n' "$tool" >&2; exit 1; }
done
git -C "$repo_root" rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
  printf 'assemble-public.sh: %s must be a Git repository (only tracked files are exported)\n' "$repo_root" >&2
  exit 1
}

stage=$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-public.XXXXXX")
cleanup() {
  rm -rf "$stage" "$stage.sed"
}
trap cleanup EXIT INT TERM

# Copy Git-tracked files under the given paths (relative to repo root) into $stage.
# Untracked local files (drafts, keys, target/) can never leak.
copy_tracked() {
  git -C "$repo_root" -c core.quotePath=false ls-files -z -- "$@" \
    | (cd "$repo_root" && COPYFILE_DISABLE=1 tar --null -T - -cf -) \
    | (cd "$stage" && tar -xf -)
}

# Replace the header of a file: everything preceding the first line matching $2 is replaced
# by stdin.
replace_header() {
  rh_file=$1
  rh_pattern=$2
  grep -q -- "$rh_pattern" "$rh_file" || {
    printf 'assemble-public.sh: pattern "%s" not found in %s\n' "$rh_pattern" "$rh_file" >&2
    exit 1
  }
  cat > "$rh_file.head"
  sed -n "/$rh_pattern/,\$p" "$rh_file" > "$rh_file.tail"
  cat "$rh_file.head" "$rh_file.tail" > "$rh_file"
  rm -f "$rh_file.head" "$rh_file.tail"
}

# Portable in-place sed (GNU and BSD).
sed_inplace() {
  si_file=$1
  shift
  sed "$@" "$si_file" > "$si_file.tmp"
  mv "$si_file.tmp" "$si_file"
}

# --- 1. Server: core and OSS modules only. ---
server_paths="server/Cargo.toml server/Cargo.lock server/README.md server/.gitignore server/tests/e2e.sh"
for member in $OSS_SERVER_MEMBERS; do
  if [ ! -f "$repo_root/server/$member/Cargo.toml" ]; then
    printf 'assemble-public.sh: OSS member not found: server/%s\n' "$member" >&2
    exit 1
  fi
  server_paths="$server_paths server/$member"
done
# shellcheck disable=SC2086 # space-free path list, intentional word splitting
copy_tracked $server_paths
# The enabled implementation is private SaaS code. The public tree keeps only the compile-time
# no-op telemetry module, so the OSS export has no OTLP source or configuration surface.
rm -f "$stage/server/crates/gateway/src/telemetry_enabled.rs"
rm -f "$stage/server/crates/gateway/src/tests/proxy_telemetry.rs"
rm -f "$stage/server/crates/gateway/src/tests/push_telemetry.rs"
# Strip the private feature and optional OTLP dependencies from the public manifest. The export
# keeps a self-contained no-op telemetry module, so `cargo --locked` has no OTLP packages at all.
python3 - "$stage/server/crates/gateway/Cargo.toml" "$stage/server/crates/gateway/src/telemetry.rs" \
  "$stage/server/crates/gateway/src/proxy.rs" "$stage/server/crates/gateway/src/push.rs" \
  "$stage/server/README.md" "$stage/server/crates/gateway/src/lib.rs" <<'PY'
import pathlib, re, sys
manifest, telemetry, proxy, push, readme, gateway_lib = map(pathlib.Path, sys.argv[1:])
text = manifest.read_text(encoding="utf-8")
text = re.sub(r'\ntelemetry = \[.*?\n\]\n', '\n', text, count=1, flags=re.S)
text = re.sub(r'^opentelemetry(?:_sdk|-otlp|-http|-proto)? = .*\n', '', text, flags=re.M)
text = re.sub(r'^prost = .*\n', '', text, flags=re.M)
text = re.sub(r'^# OpenTelemetry.*\n', '', text, flags=re.M)
# Remove optional dependencies whose path is outside the copied public workspace.
removed_deps = set()
def keep_dependency(match):
    line = match.group(0)
    path_match = re.search(r'path = "([^"]+)"', line)
    if path_match and not (manifest.parent / path_match.group(1)).exists():
        name = line.split('=', 1)[0].strip()
        removed_deps.add(name)
        return ''
    return line
text = re.sub(r'(?m)^[A-Za-z0-9_-]+\s*=\s*\{[^\n]*\}\n', keep_dependency, text)
removed_features = {name.removeprefix('gitacl-') for name in removed_deps}
for feature in removed_features:
    text = re.sub(r'(?m)^' + re.escape(feature) + r'\s*=.*\n', '', text)
    text = re.sub(r'(?m)([\[ ,])\"' + re.escape(feature) + r'\"([, \]])', r'\1\2', text)
while re.search(r',\s*,', text):
    text = re.sub(r',\s*,', ',', text)
text = re.sub(r'\[\s*,', '[', text)
text = re.sub(r',\s*\]', ']', text)
text = re.sub(r'(?m)^required-features = \[.*\]\n', '', text)
# The gateway's only dev dependencies are telemetry test crates. Once removed, drop the empty
# section as well so the public manifest exposes no private feature or test dependency surface.
text = re.sub(r'\n\[dev-dependencies\]\n\s*\Z', '\n', text)
manifest.write_text(text, encoding="utf-8")
text = telemetry.read_text(encoding="utf-8")
text = re.sub(r'\n#\[cfg\(feature = "telemetry"\)\]\n#\[path = "telemetry_enabled.rs"\]\nmod enabled;\n\n#\[cfg\(feature = "telemetry"\)\]\npub use enabled::\*;\n', '\n', text, count=1)
text = text.replace('#[cfg(not(feature = "telemetry"))]\nmod disabled {', 'mod disabled {', 1)
text = text.replace('configuration handling.\n\n\nmod disabled', 'configuration handling.\n\nmod disabled', 1)
text = text.replace('#[cfg(not(feature = "telemetry"))]\npub use disabled::*;', 'pub use disabled::*;', 1)
text = text.replace('#[cfg(all(test, not(feature = "telemetry")))]\n', '#[cfg(test)]\n', 1)
text = text.replace('//! OpenTelemetry is only compiled when the `telemetry` feature is enabled. The public gateway\n//! uses this module\'s no-op implementation, which contains no OTLP dependencies or `OTEL_*`\n//! configuration handling.\n', '//! The public gateway uses this compile-time no-op implementation.\n')
telemetry.write_text(text, encoding="utf-8")
for path in (proxy, push):
    text = path.read_text(encoding="utf-8")
    text = re.sub(
        r'\n    #\[cfg\(feature = "telemetry"\)\]\n'
        r'    mod telemetry_tests \{\n'
        r'        include!\("tests/(?:proxy|push)_telemetry\.rs"\);\n'
        r'    \}\n',
        '\n', text, count=1,
    )
    text = re.sub(r'\n{3,}', '\n\n', text)
    text = re.sub(r'\n\n}\n\Z', '\n}\n', text)
    path.write_text(text, encoding="utf-8")
text = readme.read_text(encoding="utf-8")
text = re.sub(r'\n### Telemetry \(optional\)\n.*?(?=\n## Behavior)', '\n', text, count=1, flags=re.S)
readme.write_text(text, encoding="utf-8")
text = gateway_lib.read_text(encoding="utf-8")
text = text.replace('Optional OpenTelemetry export', 'Optional request telemetry export')
gateway_lib.write_text(text, encoding="utf-8")
PY

# Workspace Cargo.toml: list OSS members explicitly (no globs).
grep -q '^members = \[' "$stage/server/Cargo.toml" || {
  printf 'assemble-public.sh: unexpected members line in server/Cargo.toml (update this script)\n' >&2
  exit 1
}
members_line='members = ['
for member in $OSS_SERVER_MEMBERS; do
  members_line="$members_line\"$member\", "
done
members_line="${members_line%, }]"
sed_inplace "$stage/server/Cargo.toml" "s#^members = .*\$#$members_line#"

# Cargo.lock: drop local packages omitted from the export and dependencies no longer needed,
# then rewrite references the same way cargo does (name only, name + version, or
# name + version + source depending on what remains ambiguous).
python3 - "$stage/server" <<'PY'
import pathlib, re, sys

server = pathlib.Path(sys.argv[1])
lock_path = server / "Cargo.lock"
text = lock_path.read_text(encoding="utf-8")
# The source lock was generated with the private feature available. Remove those stale
# dependency edges from the exported gateway package before reachability pruning.
def strip_private_edges(m):
    block = m.group(0)
    block = re.sub(r'(?m)^ "opentelemetry(?:[^" ]*)?",\n', '', block)
    block = re.sub(r'(?m)^ "prost",\n', '', block)
    return block
text = re.sub(r'(?ms)^\[\[package\]\]\nname = "git-acl-gateway".*?(?=\n\n|\Z)', strip_private_edges, text, count=1)
# `hmac 0.12.1` (only used by private `gitacl-tenant-saas`) enables `digest 0.10.7`'s optional
# `subtle` dependency; OSS `sha2 0.10.9` uses `digest 0.10.7` without `subtle`.
def strip_digest_subtle(m):
    return re.sub(r'(?m)^ "subtle",\n', '', m.group(0))
text = re.sub(
    r'(?ms)^\[\[package\]\]\nname = "digest"\nversion = "0\.10\.7".*?(?=\n\n|\Z)',
    strip_digest_subtle,
    text,
    count=1,
)

# Names of exported local packages.
members = set()
for manifest in sorted(server.glob("*/*/Cargo.toml")):
    m = re.search(r'(?ms)^\[package\]\s.*?^name\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8"))
    if not m:
        sys.exit(f"assemble-public.sh: package name not found in {manifest}")
    members.add(m.group(1))

blocks = text.split("\n\n")
header, pkg_blocks, trailer = [], [], []
for b in blocks:
    if b.lstrip().startswith("[[package]]"):
        if trailer:
            sys.exit("assemble-public.sh: Cargo.lock: package found after trailing section")
        pkg_blocks.append(b)
    elif pkg_blocks:
        trailer.append(b)
    else:
        header.append(b)

def parse(block):
    name = re.search(r'(?m)^name = "([^"]+)"$', block).group(1)
    version = re.search(r'(?m)^version = "([^"]+)"$', block).group(1)
    src = re.search(r'(?m)^source = "([^"]+)"$', block)
    deps_m = re.search(r'(?ms)^dependencies = \[\n(.*?)^\]', block)
    deps = re.findall(r'(?m)^ "([^"]+)",$', deps_m.group(1)) if deps_m else []
    return {"name": name, "version": version, "source": src.group(1) if src else None,
            "deps": deps, "block": block}

pkgs = [parse(b) for b in pkg_blocks]
by_name = {}
for p in pkgs:
    by_name.setdefault(p["name"], []).append(p)
# Drop local workspace packages omitted from the public allowlist. External package edges remain
# strict and are validated below.
local_names = {p["name"] for p in pkgs if p["source"] is None}
for p in pkgs:
    p["deps"] = [d for d in p["deps"] if not (d.split(" ", 1)[0] in local_names and d.split(" ", 1)[0] not in members)]

def resolve(dep):
    parts = dep.split(" ")
    cands = by_name.get(parts[0], [])
    if len(parts) >= 2:
        cands = [c for c in cands if c["version"] == parts[1]]
    if len(parts) >= 3:
        src = parts[2].strip("()")
        cands = [c for c in cands if c["source"] == src]
    if len(cands) != 1:
        sys.exit(f"assemble-public.sh: Cargo.lock: ambiguous or missing reference: {dep}")
    return cands[0]

local = [p for p in pkgs if p["source"] is None]
roots = [p for p in local if p["name"] in members]
missing = members - {p["name"] for p in roots}
if missing:
    sys.exit(f"assemble-public.sh: exported packages missing from Cargo.lock: {sorted(missing)}")

keep, todo = set(), list(roots)
while todo:
    p = todo.pop()
    if id(p) in keep:
        continue
    keep.add(id(p))
    for d in p["deps"]:
        q = resolve(d)
        if q["source"] is None and q["name"] not in members:
            sys.exit(f"assemble-public.sh: {p['name']} depends on unexported package {q['name']}")
        todo.append(q)

kept = [p for p in pkgs if id(p) in keep]
versions = {}
for p in kept:
    versions.setdefault(p["name"], {}).setdefault(p["version"], 0)
    versions[p["name"]][p["version"]] += 1

def encode(q):
    counts = versions[q["name"]]
    if counts[q["version"]] == 1:
        return q["name"] if len(counts) == 1 else f'{q["name"]} {q["version"]}'
    return f'{q["name"]} {q["version"]} ({q["source"]})'

out = []
for p in kept:
    block = p["block"]
    if p["deps"]:
        new = "".join(f' "{encode(resolve(d))}",\n' for d in p["deps"])
        block = re.sub(r'(?ms)^dependencies = \[\n.*?^\]', lambda _m: "dependencies = [\n" + new + "]", block)
    out.append(block.rstrip("\n"))

result = "\n\n".join([h.rstrip("\n") for h in header] + out + [t.rstrip("\n") for t in trailer if t.strip()])
lock_path.write_text(result + "\n", encoding="utf-8")
removed = sorted({p["name"] for p in pkgs} - {p["name"] for p in kept})
print("Cargo.lock: removed packages:", ", ".join(removed) if removed else "none")
PY

# --- 2. gfct CLI, with the two test helpers required by its integration tests. ---
copy_tracked cli
# shellcheck disable=SC2086 # space-free path list, intentional word splitting
copy_tracked $CLI_TEST_HELPERS

# --- 3. Docker / Railway packaging, adapted for the root of a standalone repo. ---
cp "$repo_root/dist/entrypoint.sh" "$stage/entrypoint.sh"
cp "$repo_root/dist/versions.env" "$stage/versions.env"
cp "$repo_root/dist/git-acl.example.env" "$stage/git-acl.example.env"
cp "$repo_root/dist/Dockerfile" "$stage/Dockerfile"
cp "$repo_root/dist/docker-compose.yml" "$stage/docker-compose.yml"
cp "$repo_root/dist/railway/railway.toml" "$stage/railway.toml"

replace_header "$stage/Dockerfile" '^ARG RUST_TAG=' <<EOF
# BuildKit is required for RUN --mount=type=cache (Docker 23+ default, or DOCKER_BUILDKIT=1).

# gitfacet-server image: Rust gateway with a native Alpine Git runtime.
# Built from the root of this repository:
#   docker build -t gitfacet-server .
# Published image: $PUBLIC_IMAGE (signature and provenance: see README.md).
# Pinned versions: versions.env (same values as the ARGs below).

EOF
sed_inplace "$stage/Dockerfile" \
  -e 's#^COPY --chmod=0755 dist/entrypoint\.sh /usr/local/bin/entrypoint.sh$#COPY --chmod=0755 entrypoint.sh /usr/local/bin/entrypoint.sh#' \
  -e 's#org\.opencontainers\.image\.title="git-acl"#org.opencontainers.image.title="gitfacet-server"#' \
  -e 's#^\( *org\.opencontainers\.image\.description=\)".*"$#\1"GitFacet gateway with native Git runtime"#' \
  -e 's#dist/Dockerfile#Dockerfile#g'
grep -q '^COPY --chmod=0755 entrypoint\.sh /usr/local/bin/entrypoint\.sh$' "$stage/Dockerfile"
grep -q 'org\.opencontainers\.image\.title="gitfacet-server"' "$stage/Dockerfile"
grep -q 'org\.opencontainers\.image\.description="GitFacet gateway with native Git runtime"$' "$stage/Dockerfile"

# entrypoint.sh: identical except for removing an env var that does not exist in the OSS edition.
sed_inplace "$stage/entrypoint.sh" \
  -e 's/ -u INTERNAL_API_SECRET//' \
  -e 's#dist/Dockerfile#Dockerfile#g'
chmod 0755 "$stage/entrypoint.sh"

replace_header "$stage/versions.env" '^$' <<'EOF'
# Pinned versions for the image (Dockerfile). Digests: multi-architecture index, obtained via
# `docker buildx imagetools inspect <image>:<tag>`. The Dockerfile ARG defaults mirror these
# values; PUBLIC_MANIFEST.json records them as well.
EOF

sed_inplace "$stage/git-acl.example.env" \
  -e 's#dist/docker-compose\.yml#docker-compose.yml#g' \
  -e 's#dist/git-acl\.local\.env#git-acl.local.env#g' \
  -e 's#dist/railway/README\.md#server/README.md#g'

replace_header "$stage/railway.toml" '^\[build\]$' <<'EOF'
# Railway template for gitfacet-server: Railway builds the Dockerfile at the root of this repo.
# Settings (identity, protected repository, token): service variables, see README.md.

EOF
sed_inplace "$stage/railway.toml" -e 's#^dockerfilePath = "dist/Dockerfile"$#dockerfilePath = "Dockerfile"#'
grep -q '^dockerfilePath = "Dockerfile"$' "$stage/railway.toml"

replace_header "$stage/docker-compose.yml" '^name: git-acl$' <<EOF
# Deployment example for gitfacet-server.
#
#   cp git-acl.example.env git-acl.local.env   # fill in (git-ignored)
#   docker compose up --build
#
# The image uses native Alpine Git, with the persistent cache mounted at /cache.
# Image: built locally or pulled from the public registry with
#   GITACL_IMAGE=$PUBLIC_IMAGE:latest docker compose up
EOF
sed_inplace "$stage/docker-compose.yml" \
  -e 's#^    context: \.\.$#    context: .#' \
  -e 's#^    dockerfile: dist/Dockerfile$#    dockerfile: Dockerfile#'
grep -q '^    context: \.$' "$stage/docker-compose.yml"
grep -q '^    dockerfile: Dockerfile$' "$stage/docker-compose.yml"

cat <<'EOF' > "$stage/.dockerignore"
# Build context: the Dockerfile only reads server/ and entrypoint.sh.
.git
cli
tests
**/target
*.local.env
**/*.local.env
# Potential secrets: env files, keys (including test fixture keys), tokens.
**/.env
**/.env.*
!**/.env.example
**/*.pem
**/hosts.json
EOF

cat <<'EOF' > "$stage/.gitignore"
# Build artifacts and local settings (secrets).
target/
*.local.env
EOF

# --- 4. Files specific to the public repository (license, security, dependency policy). ---
public_src="$repo_root/dist/public-repo"
for f in LICENSE SECURITY.md deny.toml .trivyignore; do
  cp "$public_src/$f" "$stage/$f"
done
cp "$public_src/README.public.md" "$stage/README.md"

# --- 5. References to directories and private/dev placeholders stripped for public export. ---
# Covers comments, prose, and example/test repo or issuer string literals (including code/test
# strings in server/crates/gateway/src/proxy.rs, server/crates/acl/tests/compile.rs,
# server/modules/tenant-single/src/lib.rs, and server/tests/e2e.sh, whose exported code is
# re-tested by tests/ci/verify-public-export.sh). Any new reference fails
# tests/ci/verify-public-export.sh, which points to what needs fixing.
# Usage: redact FILE <<'SED' ... SED (sed rules read from stdin).
redact() {
  cat > "$stage.sed"
  sed -f "$stage.sed" "$1" > "$1.tmp"
  mv "$1.tmp" "$1"
  rm -f "$stage.sed"
}
redact "$stage/server/crates/gateway/src/lib.rs" <<'SED'
s#^//! `gitfacet-saas`) choisissent#//! ou tout autre assemblage) choisissent#
SED
redact "$stage/server/crates/gateway/src/proxy.rs" <<'SED'
s#etdej/git-acl-demo#example/git-acl-demo#g
SED
redact "$stage/server/crates/acl/tests/compile.rs" <<'SED'
s# Les cas de rôle reprennent web/lib/acl\.test\.ts\.$##
s#etdej/git-acl-demo#example/git-acl-demo#g
SED
redact "$stage/server/crates/acl/src/push_policy.rs" <<'SED'
s#(openspec/changes/mvp-phase-1/specs/controle-push et$#(spécifications controle-push et#
SED
redact "$stage/server/crates/acl/src/periods.rs" <<'SED'
s# (openspec/changes/mvp-phase-1/design\.md, section 7)\.$#.#
SED
redact "$stage/server/README.md" <<'SED'
s#etdej/git-acl-demo#example/git-acl-demo#g
s#du front `web/` et se colle#de l'interface web de votre fournisseur et se colle#
s# Le banc complet, avec un amont local qui bouge, est `tests/e2e/run\.sh` à la racine du dépôt\.$##
s#of the `web/` frontend and pasted#of your provider's web UI and pasted#
s# The full harness, with a live local upstream, is `tests/e2e/run\.sh` at the repository root\.$##
s# The full test suite, with a live local upstream, is `tests/e2e/run\.sh` at the repository root\.$##
SED
redact "$stage/server/modules/tenant-single/src/lib.rs" <<'SED'
s#etdej/git-acl-demo#example/git-acl-demo#g
SED
redact "$stage/server/tests/e2e.sh" <<'SED'
s#^REPO=etdej/git-acl-demo$#REPO=${GITACL_E2E_REPO:-example/git-acl-demo}#
s#etdej/git-acl-demo#example/git-acl-demo#g
SED
redact "$stage/README.md" <<'SED'
s#etdej/git-acl-demo#example/git-acl-demo#g
SED

# --- 6. Normalized permissions (Git only tracks the executable bit). ---
find "$stage" -type d -exec chmod 0755 {} +
find "$stage" -type f -perm -u+x -exec chmod 0755 {} +
find "$stage" -type f ! -perm -u+x -exec chmod 0644 {} +

# --- 7. Integrity checks before writing the manifest. ---
for req in \
  Dockerfile entrypoint.sh docker-compose.yml railway.toml git-acl.example.env versions.env \
  .dockerignore .gitignore LICENSE README.md SECURITY.md deny.toml .trivyignore \
  server/Cargo.toml server/Cargo.lock cli/Cargo.toml cli/Cargo.lock cli/src/main.rs \
  tests/e2e/oidc/mock-idp.py tests/e2e/live/fake-browser.sh
do
  if [ ! -f "$stage/$req" ]; then
    printf 'assemble-public.sh: required file missing: %s\n' "$req" >&2
    exit 1
  fi
done
for member in $OSS_SERVER_MEMBERS; do
  if [ ! -f "$stage/server/$member/Cargo.toml" ]; then
    printf "assemble-public.sh: OSS member missing from export: server/%s\n" "$member" >&2
    exit 1
  fi
done
for forbidden in \
  .github web infra docs openspec site dist admin-cli \
  server/crates/saas server/modules/tenant-saas \
  server/target cli/target
do
  if [ -e "$stage/$forbidden" ]; then
    printf 'assemble-public.sh: forbidden entry present: %s\n' "$forbidden" >&2
    exit 1
  fi
done
if [ -n "$(find "$stage" ! -type f ! -type d)" ]; then
  printf "assemble-public.sh: symlink or special file in export\n" >&2
  exit 1
fi
# Only allowlisted members exist under server/crates and server/modules.
for d in "$stage"/server/crates/* "$stage"/server/modules/*; do
  rel=${d#"$stage"/server/}
  listed=0
  for member in $OSS_SERVER_MEMBERS; do
    if [ "$member" = "$rel" ]; then
      listed=1
    fi
  done
  if [ "$listed" -ne 1 ]; then
    printf 'assemble-public.sh: directory not on allowlist: server/%s\n' "$rel" >&2
    exit 1
  fi
done

# --- 8. Deterministic manifest. ---
source_commit="${SOURCE_COMMIT:-}"
if [ -z "$source_commit" ]; then
  source_commit=$(git -C "$repo_root" rev-parse HEAD 2>/dev/null || printf 'unknown')
fi
case "$source_commit" in
  unknown) ;;
  *[!0-9a-f]* | '')
    printf 'assemble-public.sh: invalid SOURCE_COMMIT (expected commit SHA)\n' >&2
    exit 2
    ;;
esac
oss_tree_sha256=$(tree_hash "$stage")
python3 - "$stage" "$PUBLIC_REPOSITORY" "$source_commit" "$oss_tree_sha256" <<'PY'
import json, pathlib, sys

stage, repository, source_commit, tree = sys.argv[1:5]
versions = {}
for line in pathlib.Path(stage, "versions.env").read_text(encoding="utf-8").splitlines():
    line = line.strip()
    if line and not line.startswith("#"):
        key, _, value = line.partition("=")
        versions[key] = value
manifest = {
    "schema_version": 1,
    "repository": repository,
    "source_commit": source_commit,
    "oss_tree_sha256": tree,
    "versions": dict(sorted(versions.items())),
}
pathlib.Path(stage, "PUBLIC_MANIFEST.json").write_text(
    json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
)
PY
chmod 0644 "$stage/PUBLIC_MANIFEST.json"

# --- 9. Governance (opt-in only): workflows, CODEOWNERS, dependabot. ---
if [ "$with_governance" -eq 1 ]; then
  cp -R "$public_src/.github" "$stage/.github"
  find "$stage/.github" -type d -exec chmod 0755 {} +
  find "$stage/.github" -type f -exec chmod 0644 {} +
fi

rm -rf "$out_dir"
mkdir -p "$out_dir"
cp -R -p "$stage"/. "$out_dir"/

printf 'public export assembled in %s (source_commit=%s, oss_tree_sha256=%s, governance=%s)\n' \
  "$out_dir" "$source_commit" "$oss_tree_sha256" "$with_governance"
