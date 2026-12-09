#!/usr/bin/env node
// Lanceur de migrations Postgres : node db/migrate.mjs
// - verrou de session pg_advisory_lock (un seul conteneur migre à la fois) ;
// - table schema_migrations (version, empreinte SHA-256, date) ;
// - un fichier déjà appliqué puis modifié → arrêt en erreur, rien n'est modifié ;
// - chaque nouveau fichier est appliqué dans une transaction.
// GITFACET_MIGRATE_ON_START=0 saute la migration (utile au démarrage du conteneur).
import path from "node:path";
import { fileURLToPath } from "node:url";
import pg from "pg";
import { migrate } from "./migrate-lib.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

async function main() {
  if (process.argv.includes("--on-start") && process.env.GITFACET_MIGRATE_ON_START === "0") {
    console.log("migrations : sautées (GITFACET_MIGRATE_ON_START=0)");
    return;
  }
  const url = process.env.DATABASE_URL;
  if (!url) throw new Error("DATABASE_URL absente");
  const client = new pg.Client({ connectionString: url, connectionTimeoutMillis: 10_000 });
  await client.connect();
  try {
    await migrate(client, process.env.GITFACET_MIGRATIONS_DIR || path.join(here, "migrations"));
  } finally {
    await client.end();
  }
}

main().catch((err) => {
  // Jamais l'adresse de la base (elle contient le mot de passe) : seulement le message.
  console.error(`migrations : ${err.message}`);
  process.exit(1);
});
