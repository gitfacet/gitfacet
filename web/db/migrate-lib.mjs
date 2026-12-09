// Logique du lanceur de migrations, séparée pour être testée sans Postgres.
import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";

/** Clé du verrou de session Postgres (pg_advisory_lock) : deux conteneurs ne migrent jamais en même temps. */
export const LOCK_KEY = 7243019011;

export const CREATE_TABLE = `CREATE TABLE IF NOT EXISTS schema_migrations (
  version    text PRIMARY KEY,
  checksum   text NOT NULL,
  applied_at timestamptz NOT NULL DEFAULT now()
)`;

export function sha256(text) {
  return createHash("sha256").update(text, "utf8").digest("hex");
}

/** Fichiers `*.sql` du dossier, triés par nom, avec leur empreinte. */
export async function readMigrations(dir) {
  const names = (await readdir(dir)).filter((n) => n.endsWith(".sql")).sort();
  const out = [];
  for (const name of names) {
    const sql = await readFile(path.join(dir, name), "utf8");
    out.push({ version: name.replace(/\.sql$/, ""), sql, checksum: sha256(sql) });
  }
  return out;
}

/**
 * Compare les fichiers aux migrations déjà appliquées.
 * Une empreinte différente arrête tout avant la moindre écriture.
 */
export function plan(files, applied) {
  const known = new Map(applied.map((r) => [r.version, r.checksum]));
  for (const f of files) {
    const sum = known.get(f.version);
    if (sum !== undefined && sum !== f.checksum) {
      throw new Error(`migration ${f.version} modifiée après application (empreinte différente) : arrêt, rien n'est appliqué`);
    }
  }
  return files.filter((f) => !known.has(f.version));
}

/**
 * Applique les migrations en attente. `client` expose `query(text, params)` (pg.Client).
 * Retourne la liste des versions appliquées.
 */
export async function migrate(client, dir, log = console.log) {
  await client.query("SELECT pg_advisory_lock($1)", [LOCK_KEY]);
  try {
    await client.query(CREATE_TABLE);
    const { rows } = await client.query("SELECT version, checksum FROM schema_migrations ORDER BY version");
    const pending = plan(await readMigrations(dir), rows);
    for (const m of pending) {
      await client.query("BEGIN");
      try {
        await client.query(m.sql);
        await client.query("INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)", [m.version, m.checksum]);
        await client.query("COMMIT");
      } catch (err) {
        await client.query("ROLLBACK");
        throw new Error(`migration ${m.version} en échec : ${err.message}`);
      }
      log(`migration appliquée : ${m.version}`);
    }
    if (pending.length === 0) log("migrations : base à jour");
    return pending.map((m) => m.version);
  } finally {
    await client.query("SELECT pg_advisory_unlock($1)", [LOCK_KEY]).catch(() => {});
  }
}
