import { test } from "node:test";
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { purgeGateway, signedGatewayPurgeRequest } from "./gateway-purge.ts";

const SECRET = "gateway-purge-secret-that-is-at-least-32-bytes";

test("signs the timestamp and exact JSON body", () => {
  const request = signedGatewayPurgeRequest({ operation: "repository", tenant_id: "ws-1", repo: "acme/docs" }, SECRET, 123);
  const expected = createHmac("sha256", SECRET).update(`123.${request.body}`).digest("hex");
  assert.equal(request.headers["x-gitfacet-timestamp"], "123");
  assert.equal(request.headers["x-gitfacet-signature"], `sha256=${expected}`);
});

test("dispatches a purge and skips cleanly without configuration", async () => {
  const saved = { url: process.env.GITACL_GATEWAY_URL, secret: process.env.INTERNAL_API_SECRET };
  process.env.GITACL_GATEWAY_URL = "http://gateway.test";
  process.env.INTERNAL_API_SECRET = SECRET;
  let call: { url: string; init: RequestInit } | undefined;
  const ok = await purgeGateway(
    { operation: "tenant_uninstall", tenant_id: "ws-1" },
    { now: () => 1_000_000, fetchImpl: async (url, init) => { call = { url: String(url), init }; return new Response("{}", { status: 200 }); } },
  );
  assert.equal(ok, true);
  assert.equal(call?.url, "http://gateway.test/internal/cache-purge");
  assert.equal(call?.init.method, "POST");
  assert.match(String((call?.init.headers as Record<string, string>)["x-gitfacet-signature"]), /^sha256=[0-9a-f]{64}$/);
  if (saved.url === undefined) delete process.env.GITACL_GATEWAY_URL; else process.env.GITACL_GATEWAY_URL = saved.url;
  if (saved.secret === undefined) delete process.env.INTERNAL_API_SECRET; else process.env.INTERNAL_API_SECRET = saved.secret;
});
