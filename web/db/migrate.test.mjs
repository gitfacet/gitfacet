// Migration runner tests without Postgres: order, idempotence, modified checksum -> failure.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { migrate, plan, readMigrations, sha256 } from "./migrate-lib.mjs";

function fakeClient() {
  const applied = [];
  const executed = [];
  return {
    applied,
    executed,
    async query(text, params) {
      if (text.startsWith("SELECT version, checksum")) return { rows: applied.map((a) => ({ ...a })) };
      if (text.startsWith("INSERT INTO schema_migrations")) applied.push({ version: params[0], checksum: params[1] });
      else if (!/^(SELECT pg_advisory|CREATE TABLE IF NOT EXISTS schema_migrations|BEGIN|COMMIT|ROLLBACK)/.test(text)) executed.push(text);
      return { rows: [] };
    },
  };
}

async function dir(files) {
  const d = await mkdtemp(path.join(tmpdir(), "mig-"));
  for (const [name, sql] of Object.entries(files)) await writeFile(path.join(d, name), sql);
  return d;
}

test("files applied in filename order, once only", async () => {
  const d = await dir({ "0002_b.sql": "B;", "0001_a.sql": "A;", "README.md": "x" });
  const c = fakeClient();
  assert.deepEqual(await migrate(c, d, () => {}), ["0001_a", "0002_b"]);
  assert.deepEqual(c.executed, ["A;", "B;"]);
  assert.deepEqual(await migrate(c, d, () => {}), []);
  assert.deepEqual(c.executed, ["A;", "B;"]);
});

test("modified checksum -> failure, nothing applied", async () => {
  const d = await dir({ "0001_a.sql": "A;", "0002_b.sql": "B;" });
  const files = await readMigrations(d);
  assert.throws(() => plan(files, [{ version: "0001_a", checksum: sha256("other") }]), /modified/);
  const c = fakeClient();
  c.applied.push({ version: "0001_a", checksum: sha256("A; -- modified") });
  await assert.rejects(migrate(c, d, () => {}), /modified/);
  assert.deepEqual(c.executed, []);
});

test("repository migrations are readable and 0001 precedes 0002", async () => {
  const files = await readMigrations(new URL("./migrations", import.meta.url).pathname);
  assert.deepEqual(files.map((f) => f.version).slice(0, 2), ["0001_workspaces", "0002_github_installations"]);
});
