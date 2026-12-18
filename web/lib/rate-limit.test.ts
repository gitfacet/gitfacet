import test from "node:test";
import { randomBytes } from "node:crypto";
import assert from "node:assert/strict";
import { betterAuth } from "better-auth";
import { memoryAdapter } from "better-auth/adapters/memory";
import { emailOTP, jwt } from "better-auth/plugins";
import { oauthDeviceAuthorization, oauthProvider } from "@better-auth/oauth-provider";
import { NextRequest } from "next/server.js";
import { getIP } from "@better-auth/core/utils/ip";
import { AUTH_IP_HEADER, authHeaders, authRequest, clientIP } from "./client-ip.ts";
import { authRateLimit, createRateLimiter, MemoryLimits, standardRetryAfter, tooMany } from "./rate-limit.ts";

function input(peer?: string, edge?: string) {
  const h = new Headers({ "x-forwarded-for": "1.1.1.1, 2.2.2.2", [AUTH_IP_HEADER]: "1.1.1.1" });
  if (peer) h.set("x-real-ip", peer);
  if (edge) h.set("cf-connecting-ip", edge);
  return h;
}

test("untrusted peers cannot choose a bucket with forwarded headers", () => {
  assert.equal(clientIP(input("104.16.0.1", "192.0.2.5"), false), "unknown");
  assert.equal(clientIP(input("192.0.2.5", "1.1.1.1"), true), "192.0.2.5");
  assert.equal(clientIP(input("::ffff:192.0.2.5"), true), "192.0.2.5");
  for (const bad of [undefined, "not-an-address", "192.0.2.5, 192.0.2.6", "192.0.2.5,", "fe80::1%lo0", "127.0.0.1:42"]) {
    assert.equal(clientIP(input(bad, "192.0.2.5"), true), "unknown");
    assert.equal(clientIP(input("104.16.0.1", bad), true), "unknown");
  }
});

test("only Cloudflare peers supply a client address, including IPv6 and mapped IPv4", () => {
  for (const peer of ["104.16.0.1", "::ffff:104.16.0.1", "2606:4700:1::1"]) {
    assert.equal(clientIP(input(peer, "192.0.2.5"), true), "192.0.2.5");
    assert.equal(clientIP(input(peer, "2001:DB8:2:3::1234"), true), clientIP(input("2001:db8:2:3::98"), true));
    assert.notEqual(clientIP(input(peer, "2001:db8:2:3::1"), true), clientIP(input("2001:db8:2:4::1"), true));
  }
  assert.equal(clientIP(input("104.32.0.1", "192.0.2.5"), true), "104.32.0.1");
});

test("Better Auth sees the same client and cannot use a spoofed internal header", async () => {
  const headers = input("192.0.2.6", "192.0.2.7");
  headers.set("cookie", "session=fixture");
  const body = new ReadableStream({
    start(controller) {
      controller.enqueue(new TextEncoder().encode("pay"));
      controller.enqueue(new TextEncoder().encode("load"));
      controller.close();
    },
  });
  const controller = new AbortController();
  const original = new NextRequest("https://example.test/api/auth/test", {
    method: "POST", headers, body, duplex: "half", signal: controller.signal,
  });
  const clean = authRequest(original, true);
  assert.equal(clean.method, "POST");
  assert.equal(clean.url, original.url);
  assert.equal(clean.bodyUsed, false);
  const options = { advanced: { ipAddress: { ipAddressHeaders: [AUTH_IP_HEADER] } } };
  assert.equal(getIP(clean, options), "192.0.2.6");
  assert.equal(clean.headers.get("cookie"), "session=fixture");
  assert.equal(clean.headers.get("x-forwarded-for"), null);
  assert.equal(await clean.text(), "payload");
  controller.abort();
  assert.equal(clean.signal.aborted, true);
  const get = authRequest(new NextRequest(original.url, { headers }), true);
  assert.equal(get.method, "GET");
  assert.equal(get.body, null);
  assert.equal(getIP(get, options), "192.0.2.6");
  assert.equal(authHeaders(headers, false).has(AUTH_IP_HEADER), false);
});

test("fixed windows expire independently, denied attempts never extend a rolling window", () => {
  const memory = new MemoryLimits();
  const rule = { max: 2, window: 2 };
  for (const rolling of [false, true]) {
    const key = String(rolling);
    const take = (time: number) => memory.consume(key, rule, rolling, time);
    assert.equal(take(0).allowed, true);
    assert.equal(take(1200).allowed, true);
    assert.deepEqual(take(1500), { allowed: false, retryAfter: rolling ? 2 : 1 });
    assert.equal(take(2000).allowed, !rolling);
    assert.equal(take(3200).allowed, true);
    assert.equal(memory.consume("other" + key, rule, rolling, 3200).allowed, true);
  }
});

test("the 10,000-key fallback cap protects blocked keys under continuous spray", () => {
  const memory = new MemoryLimits();
  const rule = { max: 1, window: 60 };
  for (let i = 0; i < 30_000; i++) assert.equal(memory.consume(String(i), rule, false, 0).allowed, i < 10_000);
  assert.equal(memory.size, 10_000);
  assert.deepEqual(memory.consume("0", rule, false, 1), { allowed: false, retryAfter: 60 });
  assert.equal(memory.consume("new", rule, false, 60_000).allowed, true);
  assert.equal(memory.size, 1);
});

test("database failure is bounded, logs omit the key, request path and error details", async () => {
  const lines: string[] = [];
  let calls = 0, now = 100;
  const limiter = createRateLimiter({
    secret: "fixture", now: () => now, log: line => lines.push(line),
    db: { async query() { calls++; throw new Error("sensitive connection string"); } },
  });
  const key = "192.0.2.1|/oauth/path";
  for (let i = 0; i < 51; i++) assert.equal((await limiter.take("access", key)).allowed, i < 50);
  assert.equal((await limiter.take("pricing", key)).allowed, true);
  assert.equal(calls, 1);
  now += 5000;
  assert.deepEqual(await limiter.take("access", key), { allowed: false, retryAfter: 595 });
  assert.equal(calls, 2);
  assert.doesNotMatch(lines.join(""), /192\.0|sensitive|fixture|oauth\/path/);
  assert.ok(lines.every(line => JSON.parse(line).event.startsWith("rate_limit.")));
});

test("forms and service tokens accept the last allowed request and refuse the next one", async () => {
  const limits = createRateLimiter({
    secret: "fixture", now: () => 0, log: () => {},
    db: { async query() { throw new Error("offline"); } },
  });
  for (const [scope, max, window] of [
    ["oauth.address", 1200, 60], ["oauth.client", 300, 60], ["access", 50, 600], ["pricing", 50, 3600],
  ] as const) {
    for (let i = 0; i < max; i++) assert.equal((await limits.take(scope, "same-key")).allowed, true, scope);
    assert.deepEqual(await limits.take(scope, "same-key"), { allowed: false, retryAfter: window }, scope);
  }
});

test("Better Auth passes ten times each route's allowance to storage with the original window", async () => {
  const baseURL = "https://example.test";
  const observed: { max: number; window: number }[] = [];
  const auth = betterAuth({
    baseURL, secret: randomBytes(32).toString("base64"), database: memoryAdapter({}),
    advanced: { ipAddress: { ipAddressHeaders: [AUTH_IP_HEADER] } },
    emailAndPassword: { enabled: true },
    plugins: [
      emailOTP({ sendVerificationOTP: async () => assert.fail("unexpected email") }),
      jwt(),
      oauthProvider({ loginPage: "/sign-in", consentPage: "/consent", allowDynamicClientRegistration: true }),
      oauthDeviceAuthorization({ verificationUri: "/device" }),
    ],
    rateLimit: {
      ...authRateLimit,
      // Stop before any endpoint runs. Inspect the rule actually resolved by the library.
      customStorage: {
        async consume(_key, rule) {
          observed.push(rule);
          return { allowed: false, retryAfter: rule.window };
        },
      },
    },
  });
  for (const [path, max, window] of [
    ["sign-in/email", 30, 10], ["sign-up/email", 30, 10], ["change-password", 30, 10],
    ["request-password-reset", 30, 60], ["email-otp/send-verification-otp", 30, 60],
    ["email-otp/verify-email", 30, 60], ["sign-in/email-otp", 30, 60],
    ["device", 50, 1800], ["oauth2/register", 50, 60], ["oauth2/token", 200, 60],
    ["oauth2/authorize", 300, 60], ["oauth2/revoke", 300, 60], ["oauth2/introspect", 1000, 60],
    ["oauth2/client/rotate-keys", 50, 60], ["oauth2/userinfo", 600, 60], ["get-session", 1000, 10],
  ] as const) {
    const response = await auth.handler(new Request(`${baseURL}/api/auth/${path}`, {
      method: ["device", "oauth2/authorize", "oauth2/userinfo", "get-session"].includes(path) ? "GET" : "POST",
      headers: { [AUTH_IP_HEADER]: "192.0.2.1" },
    }));
    assert.equal(response.status, 429, path);
    assert.deepEqual(observed.pop(), { max, window }, path);
  }
});

test("standard retry responses preserve auth cookies and the provider body", async () => {
  const original = new Response("ok");
  assert.equal(standardRetryAfter(original), original);
  const headers = new Headers({ "x-retry-after": "13" });
  headers.append("set-cookie", "a=1");
  headers.append("set-cookie", "b=2");
  const auth = standardRetryAfter(new Response("slow", { status: 429, headers }));
  assert.deepEqual(auth.headers.getSetCookie(), ["a=1", "b=2"]);
  assert.equal(await auth.text(), "slow");
  const oauth = tooMany(13);
  assert.deepEqual(await oauth.json(), { error: "slow_down" });
  for (const r of [oauth, auth]) {
    assert.equal(r.status, 429);
    assert.equal(r.headers.get("retry-after"), "13");
    assert.equal(r.headers.get("cache-control"), "no-store");
  }
});
