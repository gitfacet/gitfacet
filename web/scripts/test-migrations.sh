#!/usr/bin/env bash
# Banc des migrations Postgres de web/ (critère C-4) :
# 1. démarre un Postgres jetable dans Docker ;
# 2. lance node db/migrate.mjs deux fois : la seconde n'applique rien ;
# 3. vérifie les tables github_installations, github_webhook_deliveries et les colonnes ajoutées ;
# 4. vérifie les contraintes E6 (slug réservé, segment « .. ») ;
# 5. vérifie qu'un fichier de migration modifié après coup fait échouer le lanceur.
set -euo pipefail

WEB="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$WEB"
PG_IMAGE="${PG_IMAGE:-postgres:17-alpine@sha256:cc4e2396139bef278ab10859a6c70354cdf388d845381a01ca0aadce12f104c0}"
NAME="gitfacet-mig-test-$$"
PASS="test-only-$$"
TMP="$(mktemp -d)"

cleanup() {
  docker rm -f "$NAME" >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() { echo "ÉCHEC : $*" >&2; exit 1; }

[ -d node_modules/pg ] || npm ci --no-audit --no-fund >/dev/null

docker run -d --name "$NAME" -e POSTGRES_PASSWORD="$PASS" -e POSTGRES_DB=gitfacet -p 127.0.0.1::5432 "$PG_IMAGE" >/dev/null
PORT="$(docker port "$NAME" 5432/tcp | head -1 | sed 's/.*://')"
for _ in $(seq 1 60); do
  docker exec "$NAME" pg_isready -U postgres -d gitfacet >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$NAME" pg_isready -U postgres -d gitfacet >/dev/null || fail "Postgres ne démarre pas"
# pg_isready répond parfois avant la fin de l'initialisation : on attend une vraie requête.
for _ in $(seq 1 30); do
  docker exec "$NAME" psql -U postgres -d gitfacet -c 'SELECT 1' >/dev/null 2>&1 && break
  sleep 1
done
export DATABASE_URL="postgresql://postgres:${PASS}@127.0.0.1:${PORT}/gitfacet"

psql_q() { docker exec "$NAME" psql -U postgres -d gitfacet -tAc "$1"; }

echo "== 1er passage"
node db/migrate.mjs | tee "$TMP/run1.log"
grep -q "migration appliquée : 0001_workspaces" "$TMP/run1.log" || fail "0001 non appliquée"
grep -q "migration appliquée : 0002_github_installations" "$TMP/run1.log" || fail "0002 non appliquée"

echo "== 2e passage (rien à appliquer)"
node db/migrate.mjs | tee "$TMP/run2.log"
grep -q "migration appliquée" "$TMP/run2.log" && fail "le second passage a appliqué quelque chose"
grep -q "base à jour" "$TMP/run2.log" || fail "le second passage n'annonce pas une base à jour"
[ "$(psql_q 'SELECT count(*) FROM schema_migrations')" = "2" ] || fail "schema_migrations doit contenir 2 lignes"

echo "== Schéma"
for t in github_installations github_webhook_deliveries schema_migrations; do
  [ "$(psql_q "SELECT to_regclass('public.$t') IS NOT NULL")" = "t" ] || fail "table $t absente"
done
for c in github_repo_id default_branch private enabled updated_at; do
  [ "$(psql_q "SELECT count(*) FROM information_schema.columns WHERE table_name='workspace_repos' AND column_name='$c'")" = "1" ] \
    || fail "colonne workspace_repos.$c absente"
done
[ "$(psql_q "SELECT count(*) FROM information_schema.columns WHERE table_name='workspaces' AND column_name='updated_at'")" = "1" ] \
  || fail "colonne workspaces.updated_at absente"

echo "== Contraintes E6"
psql_q "INSERT INTO workspaces (clerk_org_id, slug, name) VALUES ('org_ok', 'acme', 'Acme')" >/dev/null
if psql_q "INSERT INTO workspaces (clerk_org_id, slug, name) VALUES ('org_bad', 'api', 'Api')" >/dev/null 2>&1; then
  fail "slug réservé accepté"
fi
WS="$(psql_q "SELECT id FROM workspaces WHERE slug='acme'")"
for bad in 'acme/..' 'acme/.hidden' 'acme/docs.git'; do
  if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo) VALUES ('$WS', '$bad')" >/dev/null 2>&1; then
    fail "nom de dépôt $bad accepté"
  fi
done
psql_q "INSERT INTO workspace_repos (workspace_id, github_repo) VALUES ('$WS', 'acme/docs')" >/dev/null

echo "== Migration modifiée après coup"
cp db/migrations/*.sql "$TMP/"
printf '\n-- modification après application\n' >> "$TMP/0002_github_installations.sql"
if GITFACET_MIGRATIONS_DIR="$TMP" node db/migrate.mjs >"$TMP/run3.log" 2>&1; then
  cat "$TMP/run3.log"
  fail "le lanceur aurait dû échouer"
fi
grep -q "modifiée après application" "$TMP/run3.log" || { cat "$TMP/run3.log"; fail "message d'erreur inattendu"; }
grep -q "$PASS" "$TMP/run3.log" && fail "le mot de passe apparaît dans la sortie"

echo "== Démarrage sauté"
GITFACET_MIGRATE_ON_START=0 DATABASE_URL= node db/migrate.mjs --on-start | grep -q "sautées" || fail "GITFACET_MIGRATE_ON_START=0 ignoré"

echo "OK : migrations idempotentes, schéma complet, contraintes E6 actives, empreinte vérifiée"
