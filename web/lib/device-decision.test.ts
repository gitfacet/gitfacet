// The /device page against the device flow production runs: oauthProvider + oauthDeviceAuthorization
// from @better-auth/oauth-provider (lib/server/auth.ts), on an in-memory database, with the `gfct`
// client seeded like migration 0005, and the browser client plugins of lib/auth-client.ts.
import { test } from "node:test";
import assert from "node:assert/strict";
import { betterAuth } from "better-auth";
import { memoryAdapter } from "better-auth/adapters/memory";
import { jwt } from "better-auth/plugins";
import { createAuthClient } from "better-auth/client";
import { oauthDeviceAuthorization, oauthProvider } from "@better-auth/oauth-provider";
import { oauthDeviceAuthorizationClient, oauthProviderClient } from "@better-auth/oauth-provider/client";
import { decideDevice, deviceErrorMessage, normalizeUserCode } from "./device-decision.ts";

const BASE = "http://localhost:3000";
const MODELS = ["user", "session", "account", "verification", "jwks", "deviceCode", "oauthClient", "oauthAccessToken", "oauthRefreshToken", "oauthConsent", "oauthClientAssertion"];

type DeviceRow = { status: string; userId: string | null; oauthClientId?: string | null; expiresAt: Date };

async function setup() {
  const db: Record<string, Record<string, unknown>[]> = Object.fromEntries(MODELS.map((m) => [m, []]));
  const now = new Date();
  // Migration 0005: gfct, a trusted native public client allowed to use the device code grant.
  db.oauthClient.push({
    id: "gfct",
    clientId: "gfct",
    name: "gfct (GitFacet CLI)",
    disabled: false,
    skipConsent: true,
    scopes: ["openid", "email", "profile", "offline_access"],
    redirectUris: ["http://127.0.0.1/callback", "http://localhost/callback"],
    tokenEndpointAuthMethod: "none",
    applicationType: "native",
    grantTypes: ["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"],
    responseTypes: ["code"],
    requirePKCE: true,
    createdAt: now,
    updatedAt: now,
  });
  const auth = betterAuth({
    baseURL: BASE,
    basePath: "/api/auth",
    secret: "test-secret-test-secret-test-secret",
    database: memoryAdapter(db),
    emailAndPassword: { enabled: true },
    disabledPaths: ["/token"],
    plugins: [
      jwt({ jwks: { keyPairConfig: { alg: "RS256", modulusLength: 2048 } } }),
      oauthProvider({ loginPage: "/sign-in", consentPage: "/oauth/consent", cachedTrustedClients: new Set(["gfct"]) }),
      oauthDeviceAuthorization({ verificationUri: "/device" }),
    ],
    logger: { disabled: true },
  });
  let cookie = "";
  const handle = async (input: RequestInfo | URL, init?: RequestInit) => {
    const headers = new Headers(init?.headers);
    if (cookie) headers.set("cookie", cookie);
    headers.set("origin", BASE);
    const res = await auth.handler(new Request(input, { ...init, headers }));
    const set = res.headers.getSetCookie().map((c) => c.split(";")[0]);
    if (set.length) cookie = set.join("; ");
    return res;
  };
  const client = createAuthClient({
    baseURL: `${BASE}/api/auth`,
    plugins: [oauthProviderClient(), oauthDeviceAuthorizationClient()],
    fetchOptions: { customFetchImpl: handle },
  });
  const signUp = await client.signUp.email({ email: "ada@example.com", password: "correct horse battery", name: "Ada" });
  assert.equal(signUp.error, null);
  assert.ok(cookie, "signed in");
  /** What `gfct auth login --device` sends (no session cookie). */
  const issue = async () => {
    const res = await auth.handler(
      new Request(`${BASE}/api/auth/device/code`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ client_id: "gfct", scope: "openid email offline_access" }),
      }),
    );
    const body = (await res.json()) as { user_code?: string; device_code?: string };
    assert.equal(res.status, 200, JSON.stringify(body));
    lastDeviceCode = body.device_code!;
    return body.user_code!;
  };
  let lastDeviceCode = "";
  /** gfct polling the token endpoint once. */
  const poll = async () => {
    const res = await auth.handler(
      new Request(`${BASE}/api/auth/oauth2/token`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:device_code", device_code: lastDeviceCode, client_id: "gfct" }),
      }),
    );
    return { status: res.status, body: (await res.json()) as Record<string, unknown> };
  };
  const row = () => db.deviceCode[0] as unknown as DeviceRow;
  return { device: client.device, issue, poll, row, signOut: () => client.signOut() };
}

test("the code gfct gets is bound to the gfct OAuth client (production plugin, production schema)", async () => {
  const { issue, row } = await setup();
  await issue();
  assert.equal(row().oauthClientId, "gfct");
  assert.equal(row().userId, null);
});

test("approving a code nobody has read yet is refused (the bug in #188)", async () => {
  const { device, issue } = await setup();
  const code = await issue();
  const { error } = await device.approve({ userCode: code });
  assert.equal(error?.status, 400);
  assert.match(String((error as { error_description?: string }).error_description ?? error?.message), /not been claimed/);
});

test("approve: the page reads the code with the session, then approves it, and gfct gets its tokens", async () => {
  const { device, issue, poll, row } = await setup();
  const code = await issue();
  assert.deepEqual(await decideDevice(device, "approve", code), { ok: true });
  assert.equal(row().status, "approved");
  assert.ok(row().userId);
  const token = await poll();
  assert.equal(token.status, 200, JSON.stringify(token.body));
  assert.equal(typeof token.body.id_token, "string");
});

test("deny follows the same two steps, with the code typed loosely", async () => {
  const { device, issue, row } = await setup();
  const code = await issue();
  assert.deepEqual(await decideDevice(device, "deny", ` ${code.toLowerCase()} `), { ok: true });
  assert.equal(row().status, "denied");
});

test("an unknown code gets a clear message", async () => {
  const { device } = await setup();
  const out = await decideDevice(device, "approve", "ZZZZZZZZ");
  assert.equal(out.ok, false);
  assert.match((out as { message: string }).message, /unknown/);
});

test("an expired code gets a clear message", async () => {
  const { device, issue, row } = await setup();
  const code = await issue();
  row().expiresAt = new Date(Date.now() - 1000);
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

test("a session that ended is reported as such, not as an expired code", async () => {
  const { device, issue, signOut } = await setup();
  const code = await issue();
  await signOut();
  const out = await decideDevice(device, "approve", code);
  assert.equal(out.ok, false);
  assert.match((out as { message: string }).message, /Sign in again/);
});

test("normalizing and messages", () => {
  assert.equal(normalizeUserCode("  abcd efgh "), "ABCDEFGH");
  assert.match(deviceErrorMessage({ status: 401, error: "unauthorized", error_description: "Session expired" }), /Sign in again/);
  assert.match(deviceErrorMessage({ status: 400, error: "expired_token" }), /expired/);
  assert.match(deviceErrorMessage({ status: 500 }), /Something went wrong/);
});
