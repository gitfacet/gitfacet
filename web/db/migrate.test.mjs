// Lanceur de migrations sans Postgres : ordre, idempotence, empreinte modifiée → échec.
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

test("fichiers appliqués dans l'ordre des noms, une seule fois", async () => {
  const d = await dir({ "0002_b.sql": "B;", "0001_a.sql": "A;", "README.md": "x" });
  const c = fakeClient();
  assert.deepEqual(await migrate(c, d, () => {}), ["0001_a", "0002_b"]);
  assert.deepEqual(c.executed, ["A;", "B;"]);
  assert.deepEqual(await migrate(c, d, () => {}), []);
  assert.deepEqual(c.executed, ["A;", "B;"]);
});

test("empreinte modifiée → échec, rien n'est appliqué", async () => {
  const d = await dir({ "0001_a.sql": "A;", "0002_b.sql": "B;" });
  const files = await readMigrations(d);
  assert.throws(() => plan(files, [{ version: "0001_a", checksum: sha256("autre") }]), /modifiée/);
  const c = fakeClient();
  c.applied.push({ version: "0001_a", checksum: sha256("A; -- modifié") });
  await assert.rejects(migrate(c, d, () => {}), /modifiée/);
  assert.deepEqual(c.executed, []);
});

test("les migrations du dépôt se lisent et 0001 précède 0002", async () => {
  const files = await readMigrations(new URL("./migrations", import.meta.url).pathname);
  assert.deepEqual(files.map((f) => f.version).slice(0, 2), ["0001_workspaces", "0002_github_installations"]);
});
