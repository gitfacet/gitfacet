#!/bin/sh
# Assemble un dossier distribuable autonome simulant le dépôt de publication du serveur git-acl
# (code source serveur isolé dans server/, Dockerfile racine, entrypoint.sh, railway.toml,
# docker-compose.yml, versions.env, git-acl.example.env, .dockerignore, DIST_MANIFEST.txt)
# sans cli/, tests/, docs/, openspec/ ni web/.
#
# Usage : ./dist/assemble.sh [OUT_DIR]   (défaut : <racine>/dist/release)
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd)

if [ "$#" -gt 1 ]; then
  printf 'usage: %s [OUT_DIR]\n' "$0" >&2
  exit 2
fi

if [ "$#" -eq 1 ]; then
  case "$1" in
    /*) out_dir=$1 ;;
    *) out_dir="$(pwd)/$1" ;;
  esac
else
  out_dir="${repo_root}/dist/release"
fi
out_dir=${out_dir%/}

if [ -z "$out_dir" ] || [ "$out_dir" = "/" ] || [ "$out_dir" = "$repo_root" ]; then
  printf 'assemble.sh: dossier de sortie invalide : %s\n' "$out_dir" >&2
  exit 2
fi

stage=$(mktemp -d "${TMPDIR:-/tmp}/git-acl-dist.XXXXXX")
cleanup() {
  rm -rf "$stage"
}
trap cleanup EXIT INT TERM

# 1. Code source isolé du serveur uniquement (sans target/, tests/ ni *.local.env).
mkdir -p "$stage/server"
cp "$repo_root/server/Cargo.toml" "$stage/server/Cargo.toml"
cp "$repo_root/server/Cargo.lock" "$stage/server/Cargo.lock"
if [ -f "$repo_root/server/README.md" ]; then
  cp "$repo_root/server/README.md" "$stage/server/README.md"
fi
cp -R "$repo_root/server/crates" "$stage/server/crates"
cp -R "$repo_root/server/modules" "$stage/server/modules"
find "$stage/server" -type d -name target -prune -exec rm -rf {} +
find "$stage/server" -type f -name '*.local.env' -delete
# Clés de test (SEC-28) : seulement pour `cargo test`, inutiles à `cargo build --release`.
find "$stage/server" -type f -path '*/tests/fixtures/*.pem' -delete

# 2. Fichiers d'exécution et versions épinglées.
cp "$repo_root/dist/entrypoint.sh" "$stage/entrypoint.sh"
chmod 0755 "$stage/entrypoint.sh"
cp "$repo_root/dist/versions.env" "$stage/versions.env"
cp "$repo_root/dist/git-acl.example.env" "$stage/git-acl.example.env"

# 3. Dockerfile adapté à la racine du dossier autonome.
sed \
  -e 's#COPY --chmod=0755 dist/entrypoint\.sh /usr/local/bin/entrypoint\.sh#COPY --chmod=0755 entrypoint.sh /usr/local/bin/entrypoint.sh#' \
  -e 's#docker build -f dist/Dockerfile -t git-acl \.#docker build -t git-acl .#' \
  "$repo_root/dist/Dockerfile" > "$stage/Dockerfile"
grep -q '^COPY --chmod=0755 entrypoint\.sh /usr/local/bin/entrypoint\.sh$' "$stage/Dockerfile"

# 4. .dockerignore autonome.
cat <<'EOF' > "$stage/.dockerignore"
server/target
*.local.env
**/*.local.env
.git
**/.env
**/.env.*
!**/.env.example
**/*.pem
**/hosts.json
EOF

# 5. railway.toml adapté à la racine du dossier autonome.
sed \
  -e 's#dockerfilePath = "dist/Dockerfile"#dockerfilePath = "Dockerfile"#' \
  -e 's#dist/railway/railway\.toml#railway.toml#g' \
  -e 's#dist/Dockerfile#Dockerfile#g' \
  "$repo_root/dist/railway/railway.toml" > "$stage/railway.toml"
grep -q '^dockerfilePath = "Dockerfile"$' "$stage/railway.toml"

# 6. docker-compose.yml adapté à la racine du dossier autonome.
sed \
  -e 's#context: \.\.#context: .#' \
  -e 's#dockerfile: dist/Dockerfile#dockerfile: Dockerfile#' \
  -e 's#dist/Dockerfile#Dockerfile#g' \
  -e 's#dist/docker-compose\.yml#docker-compose.yml#g' \
  -e 's#dist/git-acl\.#git-acl.#g' \
  "$repo_root/dist/docker-compose.yml" > "$stage/docker-compose.yml"
grep -q 'dockerfile: Dockerfile' "$stage/docker-compose.yml"

# 7. Manifeste déterministe et README du dossier distribuable.
source_commit="${SOURCE_COMMIT:-}"
if [ -z "$source_commit" ]; then
  source_commit=$(git -C "$repo_root" rev-parse HEAD 2>/dev/null || printf 'unknown')
fi
{
  printf 'package=git-acl-dist\n'
  printf 'source_commit=%s\n' "$source_commit"
  cat "$stage/versions.env"
} > "$stage/DIST_MANIFEST.txt"

cat <<'EOF' > "$stage/README.md"
# git-acl (distribution autonome)

Ce dossier est généré automatiquement par `dist/assemble.sh` (via `.github/workflows/cd-dist.yml`)
pour simuler le futur dépôt de distribution autonome de `git-acl`, contenant uniquement le code
source du serveur et le packaging Docker/Railway (sans CLI, ni bancs E2E, ni documentation interne).

- Construction locale : `docker build -t git-acl .`
- Lancement Compose : `docker compose up --build` (après copie de `git-acl.example.env` vers `git-acl.local.env`)
- Déploiement Railway : assuré par `.github/workflows/cd-railway.yml` à partir de ce dossier seul (`railway.toml` + `Dockerfile`).
EOF

# 8. Contrôles d'intégrité du dossier assemblé.
for req in \
  Dockerfile \
  entrypoint.sh \
  railway.toml \
  docker-compose.yml \
  .dockerignore \
  versions.env \
  git-acl.example.env \
  DIST_MANIFEST.txt \
  README.md \
  server/Cargo.toml \
  server/Cargo.lock
do
  if [ ! -f "$stage/$req" ]; then
    printf 'assemble.sh: fichier requis absent : %s\n' "$req" >&2
    exit 1
  fi
done

for forbidden in cli tests docs openspec web server/target; do
  if [ -e "$stage/$forbidden" ]; then
    printf 'assemble.sh: élément interdit présent : %s\n' "$forbidden" >&2
    exit 1
  fi
done

rm -rf "$out_dir"
mkdir -p "$out_dir"
cp -a "$stage"/. "$out_dir"/

printf 'assembled standalone dist bundle in %s (source_commit=%s)\n' "$out_dir" "$source_commit"
