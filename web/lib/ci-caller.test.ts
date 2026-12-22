import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

test("dispatch, claim and reconcile use the current verified email for pending members", async () => {
  for (const route of ["dispatch", "claim", "reconcile"]) {
    const source = readFileSync(new URL("../app/api/internal/ci/" + route + "/route.ts", import.meta.url), "utf8");
    assert.match(source, /await verifiedCiCaller\(/);
    assert.doesNotMatch(source, /emails: \[\]/);
  }
  const { verifiedCiCaller } = await import("./server/ci-caller.ts");
  let verified = true;
  const query = async (sql: string, values: unknown[]) => {
    assert.equal(sql, 'SELECT email FROM "user" WHERE id = $1 AND "emailVerified"');
    assert.deepEqual(values, ["user_pending"]);
    return { rows: verified ? [{ email: "pending@example.test" }] : [] };
  };
  const resolve = () => verifiedCiCaller("user_pending", "https://id.test", query);
  const pending = { sub: "user_pending", emails: ["pending@example.test"], iss: "https://id.test" };
  assert.deepEqual(await resolve(), pending);
  assert.deepEqual(await resolve(), pending);
  verified = false;
  assert.deepEqual(await resolve(), { ...pending, emails: [] });
});
