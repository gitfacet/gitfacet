import "server-only";
import pg from "pg";

// Single connection pool per process. TLS is configured via DATABASE_URL
// (`?sslmode=require` for a public address, nothing for postgres.railway.internal).
let pool: pg.Pool | null = null;

export function getPool(): pg.Pool {
  if (!pool) {
    const url = process.env.DATABASE_URL;
    if (!url) throw new Error("DATABASE_URL is missing");
    pool = new pg.Pool({ connectionString: url, max: 5, connectionTimeoutMillis: 5_000, idleTimeoutMillis: 30_000 });
    pool.on("error", (err) => console.error("postgres: idle connection error", err.message));
  }
  return pool;
}

export type Queryable = { query<R extends pg.QueryResultRow = pg.QueryResultRow>(text: string, params?: unknown[]): Promise<pg.QueryResult<R>> };

/** Parameterized query ($1, $2...), never string concatenation. */
export function query<R extends pg.QueryResultRow = pg.QueryResultRow>(text: string, params: unknown[] = []) {
  return getPool().query<R>(text, params);
}

export async function withTransaction<T>(fn: (client: Queryable) => Promise<T>): Promise<T> {
  const client = await getPool().connect();
  try {
    await client.query("BEGIN");
    const out = await fn(client);
    await client.query("COMMIT");
    return out;
  } catch (err) {
    await client.query("ROLLBACK").catch(() => undefined);
    throw err;
  } finally {
    client.release();
  }
}

export async function ping(): Promise<void> {
  await query("SELECT 1");
}

export const pgPool = { query, withTransaction };
