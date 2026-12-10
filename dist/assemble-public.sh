#!/bin/sh
# Assemble l'arbre open source destiné au dépôt public gitfacet/gitfacet-server : cœur du
# serveur (acl, core, gateway), les six modules libres, la CLI gfct et le packaging Docker /
# Railway. Rien d'autre ne sort de ce dépôt : la liste ci-dessous est une liste blanche.
#
# Usage :
#   dist/assemble-public.sh [--with-governance] [OUT_DIR]   (défaut : /tmp/gitfacet-server-public)
#   dist/assemble-public.sh --tree-hash DIR                 (empreinte d'un arbre déjà assemblé)
#
# Par défaut, OUT_DIR ne contient JAMAIS `.github/` : les workflows du dépôt public y vivent et
# ne sont modifiés que par des humains. `--with-governance` les ajoute (dist/public-repo/.github),
# pour l'amorçage initial du dépôt public ou pour un test, jamais pour la PR de synchronisation.
#
# PUBLIC_MANIFEST.json porte `oss_tree_sha256` : empreinte de tous les fichiers de l'arbre (chemin,
# bit exécutable, contenu), hors PUBLIC_MANIFEST.json et hors `.github/`. Deux assemblages du
# même code libre donnent la même empreinte, quel que soit le commit d'origine (`source_commit`).
#
# Outils requis : git, tar, sed, python3 (stdlib). Ni cargo ni réseau.
#
# server/Cargo.lock : copie de celui du dépôt, sans les paquets privés ni les dépendances
# qu'eux seuls tiraient. Limite connue : une dépendance facultative d'une crate partagée, activée
# seulement par un paquet privé, resterait listée ; `cargo --locked` la refuserait alors dans
# tests/ci/verify-public-export.sh (porte CI), jamais en silence.
set -eu

PUBLIC_REPOSITORY="gitfacet/gitfacet-server"
PUBLIC_IMAGE="ghcr.io/gitfacet/gitfacet-server"

# Liste blanche : seuls ces chemins (fichiers suivis par Git) sont exportés.
OSS_SERVER_MEMBERS="
crates/acl
crates/core
crates/gateway
modules/identity-dev
modules/identity-oidc
modules/tenant-single
modules/upstream-github
modules/upstream-local-git
modules/policy-josh
"
# Fichiers hors cli/ dont `cargo test` de la CLI a besoin (faux fournisseur d'identité, faux
# navigateur), au même chemin relatif.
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

# Empreinte déterministe d'un arbre assemblé (voir l'en-tête).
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
            sys.exit(f"assemble-public.sh: fichier non ordinaire dans l'arbre : {rel}")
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
      [ -d "$2" ] || { printf 'assemble-public.sh: dossier introuvable : %s\n' "$2" >&2; exit 2; }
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

# Garde-fous : jamais la racine, ni le dépôt ou l'un de ses parents, ni un dossier existant qui
# n'est pas un export précédent (il serait effacé).
case "$repo_root/" in
  "$out_dir"/*)
    printf 'assemble-public.sh: dossier de sortie invalide : %s\n' "$out_dir" >&2
    exit 2
    ;;
esac
if [ -z "$out_dir" ]; then
  printf 'assemble-public.sh: dossier de sortie invalide : /\n' >&2
  exit 2
fi
if [ -e "$out_dir" ]; then
  if [ ! -d "$out_dir" ]; then
    printf "assemble-public.sh: %s existe et n'est pas un dossier\n" "$out_dir" >&2
    exit 2
  fi
  if [ -n "$(ls -A "$out_dir")" ] && [ ! -f "$out_dir/PUBLIC_MANIFEST.json" ]; then
    printf "assemble-public.sh: %s n'est pas vide et n'est pas un export précédent : refus de l'effacer\n" "$out_dir" >&2
    exit 2
  fi
fi

for tool in git tar sed python3; do
  command -v "$tool" >/dev/null 2>&1 || { printf 'assemble-public.sh: outil requis absent : %s\n' "$tool" >&2; exit 1; }
done
git -C "$repo_root" rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
  printf 'assemble-public.sh: %s doit être un dépôt Git (seuls les fichiers suivis sont exportés)\n' "$repo_root" >&2
  exit 1
}

stage=$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-public.XXXXXX")
cleanup() {
  rm -rf "$stage" "$stage.sed"
}
trap cleanup EXIT INT TERM

# Copie dans $stage les fichiers suivis par Git sous les chemins donnés (relatifs à la racine).
# Un fichier local non suivi (brouillon, clé, target/) ne peut donc pas partir.
copy_tracked() {
  git -C "$repo_root" -c core.quotePath=false ls-files -z -- "$@" \
    | (cd "$repo_root" && COPYFILE_DISABLE=1 tar --null -T - -cf -) \
    | (cd "$stage" && tar -xf -)
}

# Remplace l'en-tête d'un fichier : tout ce qui précède la première ligne correspondant au motif
# $2 est remplacé par l'entrée standard.
replace_header() {
  rh_file=$1
  rh_pattern=$2
  grep -q -- "$rh_pattern" "$rh_file" || {
    printf 'assemble-public.sh: motif « %s » absent de %s\n' "$rh_pattern" "$rh_file" >&2
    exit 1
  }
  cat > "$rh_file.head"
  sed -n "/$rh_pattern/,\$p" "$rh_file" > "$rh_file.tail"
  cat "$rh_file.head" "$rh_file.tail" > "$rh_file"
  rm -f "$rh_file.head" "$rh_file.tail"
}

# sed sur place, portable (GNU et BSD).
sed_inplace() {
  si_file=$1
  shift
  sed "$@" "$si_file" > "$si_file.tmp"
  mv "$si_file.tmp" "$si_file"
}

# --- 1. Serveur : cœur et modules libres seulement. ---
server_paths="server/Cargo.toml server/Cargo.lock server/README.md server/.gitignore server/tests/e2e.sh"
for member in $OSS_SERVER_MEMBERS; do
  if [ ! -f "$repo_root/server/$member/Cargo.toml" ]; then
    printf 'assemble-public.sh: membre libre introuvable : server/%s\n' "$member" >&2
    exit 1
  fi
  server_paths="$server_paths server/$member"
done
# shellcheck disable=SC2086 # liste de chemins sans espace, découpage voulu
copy_tracked $server_paths

# Cargo.toml de l'espace de travail : membres libres nommés un par un (plus de jokers).
grep -q '^members = \["crates/\*", "modules/\*"\]$' "$stage/server/Cargo.toml" || {
  printf 'assemble-public.sh: ligne members inattendue dans server/Cargo.toml (adapter ce script)\n' >&2
  exit 1
}
members_line='members = ['
for member in $OSS_SERVER_MEMBERS; do
  members_line="$members_line\"$member\", "
done
members_line="${members_line%, }]"
sed_inplace "$stage/server/Cargo.toml" "s#^members = .*\$#$members_line#"

# Cargo.lock : retrait des paquets locaux absents de l'export et des dépendances devenues
# inutiles, puis réécriture des renvois comme le fait cargo (nom seul, nom + version, ou
# nom + version + source selon ce qui reste ambigu).
python3 - "$stage/server" <<'PY'
import pathlib, re, sys

server = pathlib.Path(sys.argv[1])
lock_path = server / "Cargo.lock"
text = lock_path.read_text(encoding="utf-8")

# Noms des paquets locaux exportés.
members = set()
for manifest in sorted(server.glob("*/*/Cargo.toml")):
    m = re.search(r'(?ms)^\[package\]\s.*?^name\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8"))
    if not m:
        sys.exit(f"assemble-public.sh: nom de paquet introuvable dans {manifest}")
    members.add(m.group(1))

blocks = text.split("\n\n")
header, pkg_blocks, trailer = [], [], []
for b in blocks:
    if b.lstrip().startswith("[[package]]"):
        if trailer:
            sys.exit("assemble-public.sh: Cargo.lock : paquet après une section finale")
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

def resolve(dep):
    parts = dep.split(" ")
    cands = by_name.get(parts[0], [])
    if len(parts) >= 2:
        cands = [c for c in cands if c["version"] == parts[1]]
    if len(parts) >= 3:
        src = parts[2].strip("()")
        cands = [c for c in cands if c["source"] == src]
    if len(cands) != 1:
        sys.exit(f"assemble-public.sh: Cargo.lock : renvoi ambigu ou introuvable : {dep}")
    return cands[0]

local = [p for p in pkgs if p["source"] is None]
roots = [p for p in local if p["name"] in members]
missing = members - {p["name"] for p in roots}
if missing:
    sys.exit(f"assemble-public.sh: paquets exportés absents de Cargo.lock : {sorted(missing)}")

keep, todo = set(), list(roots)
while todo:
    p = todo.pop()
    if id(p) in keep:
        continue
    keep.add(id(p))
    for d in p["deps"]:
        q = resolve(d)
        if q["source"] is None and q["name"] not in members:
            sys.exit(f"assemble-public.sh: {p['name']} dépend du paquet non exporté {q['name']}")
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
print("Cargo.lock : paquets retirés :", ", ".join(removed) if removed else "aucun")
PY

# --- 2. CLI gfct, avec les deux fichiers d'essai dont ses tests ont besoin. ---
copy_tracked cli
# shellcheck disable=SC2086 # liste de chemins sans espace, découpage voulu
copy_tracked $CLI_TEST_HELPERS

# --- 3. Packaging Docker / Railway, adapté à la racine d'un dépôt autonome. ---
cp "$repo_root/dist/entrypoint.sh" "$stage/entrypoint.sh"
cp "$repo_root/dist/versions.env" "$stage/versions.env"
cp "$repo_root/dist/git-acl.example.env" "$stage/git-acl.example.env"
cp "$repo_root/dist/Dockerfile" "$stage/Dockerfile"
cp "$repo_root/dist/docker-compose.yml" "$stage/docker-compose.yml"
cp "$repo_root/dist/railway/railway.toml" "$stage/railway.toml"

replace_header "$stage/Dockerfile" '^ARG RUST_TAG=' <<EOF
# Image de gitfacet-server : passerelle Rust (server/) + josh-proxy durci, dans une seule image.
# Construite depuis la racine de ce dépôt :
#   docker build -t gitfacet-server .
# Image publiée : $PUBLIC_IMAGE (signature et provenance : voir README.md).
# Deux modes, choisis par entrypoint.sh :
#   - tout-en-un (défaut) : josh-proxy et la passerelle dans le même conteneur ;
#   - composé : GITACL_JOSH_URL pointe vers un josh-proxy externe, seule la passerelle tourne.
# Versions épinglées : versions.env (mêmes valeurs que les ARG ci-dessous).

EOF
sed_inplace "$stage/Dockerfile" \
  -e 's#^COPY --chmod=0755 dist/entrypoint\.sh /usr/local/bin/entrypoint\.sh$#COPY --chmod=0755 entrypoint.sh /usr/local/bin/entrypoint.sh#' \
  -e 's#^LABEL org\.opencontainers\.image\.title="git-acl" \\$#LABEL org.opencontainers.image.title="gitfacet-server" \\#' \
  -e 's#^\( *org\.opencontainers\.image\.description=\)".*"$#\1"Passerelle GitFacet + josh-proxy durci"#' \
  -e 's#dist/Dockerfile#Dockerfile#g'
grep -q '^COPY --chmod=0755 entrypoint\.sh /usr/local/bin/entrypoint\.sh$' "$stage/Dockerfile"
grep -q '^LABEL org\.opencontainers\.image\.title="gitfacet-server" \\$' "$stage/Dockerfile"
grep -q 'org\.opencontainers\.image\.description="Passerelle GitFacet + josh-proxy durci"$' "$stage/Dockerfile"

# entrypoint.sh : identique, sauf le nom d'une variable qui n'existe pas dans l'édition libre.
sed_inplace "$stage/entrypoint.sh" \
  -e 's/ -u INTERNAL_API_SECRET//' \
  -e 's#dist/Dockerfile#Dockerfile#g'
chmod 0755 "$stage/entrypoint.sh"

replace_header "$stage/versions.env" '^$' <<'EOF'
# Versions épinglées de l'image (Dockerfile). Empreintes : index multi-architecture, obtenu par
# `docker buildx imagetools inspect <image>:<tag>`. Les valeurs par défaut des ARG du Dockerfile
# reprennent les mêmes valeurs ; PUBLIC_MANIFEST.json les recopie.
EOF

sed_inplace "$stage/git-acl.example.env" \
  -e 's#dist/docker-compose\.yml#docker-compose.yml#g' \
  -e 's#dist/git-acl\.local\.env#git-acl.local.env#g' \
  -e 's#dist/railway/README\.md#server/README.md#g'

replace_header "$stage/railway.toml" '^\[build\]$' <<'EOF'
# Modèle Railway de gitfacet-server : Railway construit le Dockerfile de la racine de ce dépôt.
# Réglages (identité, dépôt protégé, jeton) : variables du service, voir README.md.

EOF
sed_inplace "$stage/railway.toml" -e 's#^dockerfilePath = "dist/Dockerfile"$#dockerfilePath = "Dockerfile"#'
grep -q '^dockerfilePath = "Dockerfile"$' "$stage/railway.toml"

replace_header "$stage/docker-compose.yml" '^name: git-acl$' <<EOF
# Exemple de déploiement de gitfacet-server.
#
# Mode tout-en-un (défaut) : un seul conteneur, josh-proxy durci + passerelle.
#   cp git-acl.example.env git-acl.local.env   # puis remplir (fichier ignoré par Git)
#   docker compose up --build
#
# Mode composé (profil « compose ») : josh-proxy dans son propre conteneur, la même image ne
# lance alors que la passerelle (GITACL_JOSH_URL défini). Utile pour partager un josh-proxy
# entre plusieurs passerelles ou le placer devant un amont local au lieu de GitHub :
#   docker compose --profile compose up --build git-acl-gateway
# En mode composé, la passerelle n'entretient pas les paquets du josh séparé (GITACL_JOSH_DIR
# absent, avertissement au démarrage) : josh-proxy tourne avec --gc, à surveiller sous forte charge.
#
# Image : construite localement depuis ce dépôt, ou tirée du registre public avec
#   GITACL_IMAGE=$PUBLIC_IMAGE:latest docker compose up
#
# Durcissement : chaque service tourne en lecture seule, sans capacité, sans gain de privilège,
# en utilisateur 2001, avec un /tmp en mémoire et non exécutable. La taille de /tmp doit couvrir
# le cache de josh plus GITACL_MAX_PUSH_BYTES × GITACL_MAX_CONCURRENT_PUSHES × 3 ; pour un gros
# dépôt, monter un volume nommé sur /tmp/josh-data (cache de josh).
EOF
sed_inplace "$stage/docker-compose.yml" \
  -e 's#^    context: \.\.$#    context: .#' \
  -e 's#^    dockerfile: dist/Dockerfile$#    dockerfile: Dockerfile#'
grep -q '^    context: \.$' "$stage/docker-compose.yml"
grep -q '^    dockerfile: Dockerfile$' "$stage/docker-compose.yml"

cat <<'EOF' > "$stage/.dockerignore"
# Contexte de construction : le Dockerfile ne lit que server/ et entrypoint.sh.
.git
cli
tests
**/target
*.local.env
**/*.local.env
# Secrets possibles : fichiers d'environnement, clés (dont les clés d'essai des tests), jetons.
**/.env
**/.env.*
!**/.env.example
**/*.pem
**/hosts.json
EOF

cat <<'EOF' > "$stage/.gitignore"
# Produits de compilation et réglages locaux (secrets).
target/
*.local.env
EOF

# --- 4. Fichiers propres au dépôt public (licence, sécurité, politique des dépendances). ---
public_src="$repo_root/dist/public-repo"
for f in LICENSE SECURITY.md deny.toml .trivyignore; do
  cp "$public_src/$f" "$stage/$f"
done
cp "$public_src/README.public.md" "$stage/README.md"

# --- 5. Renvois vers des dossiers qui n'existent pas dans le dépôt public. ---
# Commentaires et phrases seulement : aucun code n'est touché. Un nouveau renvoi de ce genre
# fait échouer tests/ci/verify-public-export.sh, qui dit quoi corriger.
# Usage : redact FICHIER <<'SED' … SED (règles sed lues sur l'entrée standard).
redact() {
  cat > "$stage.sed"
  sed -f "$stage.sed" "$1" > "$1.tmp"
  mv "$1.tmp" "$1"
  rm -f "$stage.sed"
}
redact "$stage/server/crates/gateway/src/lib.rs" <<'SED'
s#^//! `gitfacet-saas`) choisissent#//! ou tout autre assemblage) choisissent#
SED
redact "$stage/server/crates/acl/tests/compile.rs" <<'SED'
s# Les cas de rôle reprennent web/lib/acl\.test\.ts\.$##
SED
redact "$stage/server/crates/acl/src/push_policy.rs" <<'SED'
s#(openspec/changes/mvp-phase-1/specs/controle-push et$#(spécifications controle-push et#
SED
redact "$stage/server/crates/acl/src/periods.rs" <<'SED'
s# (openspec/changes/mvp-phase-1/design\.md, section 7)\.$#.#
SED
redact "$stage/server/README.md" <<'SED'
s#du front `web/` et se colle#de l'interface web de votre fournisseur et se colle#
s# Le banc complet, avec un amont local qui bouge, est `tests/e2e/run\.sh` à la racine du dépôt\.$##
SED

# --- 6. Droits normalisés (Git ne suit que le bit exécutable). ---
find "$stage" -type d -exec chmod 0755 {} +
find "$stage" -type f -perm -u+x -exec chmod 0755 {} +
find "$stage" -type f ! -perm -u+x -exec chmod 0644 {} +

# --- 7. Contrôles d'intégrité avant le manifeste. ---
for req in \
  Dockerfile entrypoint.sh docker-compose.yml railway.toml git-acl.example.env versions.env \
  .dockerignore .gitignore LICENSE README.md SECURITY.md deny.toml .trivyignore \
  server/Cargo.toml server/Cargo.lock cli/Cargo.toml cli/Cargo.lock cli/src/main.rs \
  tests/e2e/oidc/mock-idp.py tests/e2e/live/fake-browser.sh
do
  if [ ! -f "$stage/$req" ]; then
    printf 'assemble-public.sh: fichier requis absent : %s\n' "$req" >&2
    exit 1
  fi
done
for member in $OSS_SERVER_MEMBERS; do
  if [ ! -f "$stage/server/$member/Cargo.toml" ]; then
    printf "assemble-public.sh: membre libre absent de l'export : server/%s\n" "$member" >&2
    exit 1
  fi
done
for forbidden in \
  .github web infra docs openspec site dist \
  server/crates/saas server/modules/tenant-saas server/modules/josh-pool \
  server/target cli/target
do
  if [ -e "$stage/$forbidden" ]; then
    printf 'assemble-public.sh: élément interdit présent : %s\n' "$forbidden" >&2
    exit 1
  fi
done
if [ -n "$(find "$stage" ! -type f ! -type d)" ]; then
  printf "assemble-public.sh: lien ou fichier spécial dans l'export\n" >&2
  exit 1
fi
# Seuls les membres de la liste blanche existent sous server/crates et server/modules.
for d in "$stage"/server/crates/* "$stage"/server/modules/*; do
  rel=${d#"$stage"/server/}
  listed=0
  for member in $OSS_SERVER_MEMBERS; do
    if [ "$member" = "$rel" ]; then
      listed=1
    fi
  done
  if [ "$listed" -ne 1 ]; then
    printf 'assemble-public.sh: dossier hors liste blanche : server/%s\n' "$rel" >&2
    exit 1
  fi
done

# --- 8. Manifeste déterministe. ---
source_commit="${SOURCE_COMMIT:-}"
if [ -z "$source_commit" ]; then
  source_commit=$(git -C "$repo_root" rev-parse HEAD 2>/dev/null || printf 'unknown')
fi
case "$source_commit" in
  unknown) ;;
  *[!0-9a-f]* | '')
    printf 'assemble-public.sh: SOURCE_COMMIT invalide (empreinte de commit attendue)\n' >&2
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

# --- 9. Gouvernance (sur demande seulement) : workflows, CODEOWNERS, dependabot. ---
if [ "$with_governance" -eq 1 ]; then
  cp -R "$public_src/.github" "$stage/.github"
  find "$stage/.github" -type d -exec chmod 0755 {} +
  find "$stage/.github" -type f -exec chmod 0644 {} +
fi

rm -rf "$out_dir"
mkdir -p "$out_dir"
cp -R -p "$stage"/. "$out_dir"/

printf 'export public assemblé dans %s (source_commit=%s, oss_tree_sha256=%s, gouvernance=%s)\n' \
  "$out_dir" "$source_commit" "$oss_tree_sha256" "$with_governance"
