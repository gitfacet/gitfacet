// The /device page against a real Better Auth device authorization flow (in-memory database).
import { test } from "node:test";
import assert from "node:assert/strict";
import { betterAuth } from "better-auth";
import { memoryAdapter } from "better-auth/adapters/memory";
import { deviceAuthorization } from "better-auth/plugins/device-authorization";
import { createAuthClient } from "better-auth/client";
import { deviceAuthorizationClient } from "better-auth/client/plugins";
import { decideDevice, deviceErrorMessage, normalizeUserCode } from "./device-decision.ts";

const BASE = "http://localhost:3000";

async function setup() {
  const db: Record<string, unknown[]> = { user: [], session: [], account: [], verification: [], deviceCode: [] };
  const auth = betterAuth({
    baseURL: BASE,
    secret: "test-secret-test-secret-test-secret",
    database: memoryAdapter(db),
    emailAndPassword: { enabled: true },
    plugins: [deviceAuthorization({ verificationUri: "/device" })],
    logger: { disabled: true },
  });
  let cookie = "";
  const client = createAuthClient({
    baseURL: `${BASE}/api/auth`,
    plugins: [deviceAuthorizationClient()],
    fetchOptions: {
      customFetchImpl: async (input, init) => {
        const headers = new Headers(init?.headers);
        if (cookie) headers.set("cookie", cookie);
        headers.set("origin", BASE);
        const res = await auth.handler(new Request(input, { ...init, headers }));
        const set = res.headers.getSetCookie().map((c) => c.split(";")[0]);
        if (set.length) cookie = set.join("; ");
        return res;
      },
    },
  });
  const signUp = await client.signUp.email({ email: "ada@example.com", password: "correct horse battery", name: "Ada" });
  assert.equal(signUp.error, null);
  assert.ok(cookie, "signed in");
  const issue = async () => {
    const res = await auth.api.deviceCode({ body: { client_id: "gfct" } });
    return res.user_code;
  };
  return { client, device: client.device, issue, db };
}

test("approving a code nobody has read yet is refused by Better Auth (the bug in #188)", async () => {
  const { device, issue } = await setup();
  const code = await issue();
  const { error } = await device.approve({ userCode: code });
  assert.equal(error?.status, 400);
  assert.match(String(error?.message ?? error?.error_description), /not been claimed/);
});

test("approve: the page reads the code with the session, then approves it", async () => {
  const { device, issue, db } = await setup();
  const code = await issue();
  assert.deepEqual(await decideDevice(device, "approve", code), { ok: true });
  assert.equal((db.deviceCode[0] as { status: string }).status, "approved");
});

test("deny follows the same two steps", async () => {
  const { device, issue, db } = await setup();
  const code = await issue();
  assert.deepEqual(await decideDevice(device, "deny", ` ${code.toLowerCase()} `), { ok: true });
  assert.equal((db.deviceCode[0] as { status: string }).status, "denied");
});

test("an unknown code gets a clear message", async () => {
  const { device } = await setup();
  const out = await decideDevice(device, "approve", "ZZZZZZZZ");
  assert.equal(out.ok, false);
  assert.match((out as { message: string }).message, /unknown/);
});

test("an expired code gets a clear message", async () => {
  const { device, issue, db } = await setup();
  const code = await issue();
  (db.deviceCode[0] as { expiresAt: Date }).expiresAt = new Date(Date.now() - 1000);
  const out = await decideDevice(device, "approve", code);
  assert.equal(out.ok, false);
  assert.match((out as { message: string }).message, /expired/);
});

test("a code already approved cannot be approved twice", async () => {
  const { device, issue } = await setup();
  const code = await issue();
  assert.deepEqual(await decideDevice(device, "approve", code), { ok: true });
  const out = await decideDevice(device, "approve", code);
  assert.equal(out.ok, false);
  assert.match((out as { message: string }).message, /already been used/);
});

test("normalizing and messages", () => {
  assert.equal(normalizeUserCode("  abcd efgh "), "ABCDEFGH");
  assert.match(deviceErrorMessage({ status: 401, error: "unauthorized" }), /Sign in again/);
  assert.match(deviceErrorMessage({ status: 500 }), /Something went wrong/);
});
