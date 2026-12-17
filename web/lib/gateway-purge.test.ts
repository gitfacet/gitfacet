import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import { purgeGateway, purgeGatewayMany, signedGatewayPurgeRequest } from "./gateway-purge.ts";

const SECRET = "gateway-purge-secret-that-is-at-least-32-bytes";

test("signs method, path, timestamp, nonce, and exact body digest", () => {
  const request = signedGatewayPurgeRequest(
    { operation: "repository", tenant_id: "ws-1", repo: "acme/docs" },
    SECRET,
    123,
    "nonce-1234567890",
  );
  const digest = createHash("sha256").update(request.body).digest("hex");
  const expected = createHmac("sha256", SECRET)
    .update(`POST\n/internal/cache-purge\n123\nnonce-1234567890\n${digest}`)
    .digest("hex");
  assert.equal(request.headers["x-gitfacet-nonce"], "nonce-1234567890");
  assert.equal(request.headers["x-gitfacet-signature"], `sha256=${expected}`);
});

test("bounds concurrent repository purges", async () => {
  const old = { url: process.env.GITACL_GATEWAY_URL, internal: process.env.GITACL_GATEWAY_INTERNAL_URL, secret: process.env.INTERNAL_API_SECRET };
  process.env.GITACL_GATEWAY_URL = "http://gateway.test";
  process.env.INTERNAL_API_SECRET = SECRET;
  let active = 0;
  let maximum = 0;
  const results = await purgeGatewayMany(
    Array.from({ length: 10 }, (_, i) => ({ operation: "repository" as const, tenant_id: "ws-1", repo: `acme/repo-${i}` })),
    {
      concurrency: 3,
      fetchImpl: async () => {
        active++;
        maximum = Math.max(maximum, active);
        await new Promise((resolve) => setTimeout(resolve, 2));
        active--;
        return new Response("{}", { status: 200 });
      },
      nonce: () => `nonce-${Math.random().toString(16).slice(2)}`,
    },
  );
  assert.equal(maximum, 3);
  assert.equal(results.every(Boolean), true);
  if (old.url === undefined) delete process.env.GITACL_GATEWAY_URL; else process.env.GITACL_GATEWAY_URL = old.url;
  if (old.internal === undefined) delete process.env.GITACL_GATEWAY_INTERNAL_URL; else process.env.GITACL_GATEWAY_INTERNAL_URL = old.internal;
  if (old.secret === undefined) delete process.env.INTERNAL_API_SECRET; else process.env.INTERNAL_API_SECRET = old.secret;
});

test("missing purge configuration emits a structured warning without the secret", async () => {
  const old = { url: process.env.GITACL_GATEWAY_URL, internal: process.env.GITACL_GATEWAY_INTERNAL_URL, secret: process.env.INTERNAL_API_SECRET };
  delete process.env.GITACL_GATEWAY_URL;
  delete process.env.GITACL_GATEWAY_INTERNAL_URL;
  process.env.INTERNAL_API_SECRET = SECRET;
  const logs: string[] = [];
  assert.equal(await purgeGateway({ operation: "tenant_uninstall", tenant_id: "ws-1" }, { log: (message) => logs.push(message) }), false);
  assert.equal(JSON.parse(logs[0]).event, "gateway_purge_config_missing");
  assert.equal(logs.join("\n").includes(SECRET), false);
  if (old.url === undefined) delete process.env.GITACL_GATEWAY_URL; else process.env.GITACL_GATEWAY_URL = old.url;
  if (old.internal === undefined) delete process.env.GITACL_GATEWAY_INTERNAL_URL; else process.env.GITACL_GATEWAY_INTERNAL_URL = old.internal;
  if (old.secret === undefined) delete process.env.INTERNAL_API_SECRET; else process.env.INTERNAL_API_SECRET = old.secret;
});
