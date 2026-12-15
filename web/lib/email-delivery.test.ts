// A refused email is never reported as sent: @better-auth/infra's sendEmail resolves
// { success: false, error } instead of throwing, and Better Auth answers "sent" to the browser anyway.
import { test } from "node:test";
import assert from "node:assert/strict";
import { deliverEmail, maskEmail } from "./email-delivery.ts";

const base = { what: "email-verification code", to: "alice@example.com", devLine: "123456", production: true, logEmails: false };

function quiet<T>(fn: () => Promise<T>): Promise<{ result?: T; error?: unknown; logs: string[] }> {
  const logs: string[] = [];
  const saved = { error: console.error, info: console.info };
  console.error = (...a: unknown[]) => void logs.push(`error ${a.join(" ")}`);
  console.info = (...a: unknown[]) => void logs.push(`info ${a.join(" ")}`);
  return fn()
    .then((result) => ({ result, logs }), (error) => ({ error, logs }))
    .finally(() => Object.assign(console, saved));
}

test("an accepted email resolves without logging", async () => {
  const out = await quiet(() => deliverEmail({ ...base, apiKey: "ba_x" }, async () => ({ success: true, messageId: "m1" })));
  assert.equal(out.error, undefined);
  assert.deepEqual(out.logs, []);
});

test("a refused email (invalid API key) is logged with its reason and thrown", async () => {
  const out = await quiet(() => deliverEmail({ ...base, apiKey: "ba_x" }, async () => ({ success: false, error: "Invalid API key" })));
  assert.match(String(out.error), /email not sent: email-verification code to a\*\*\*@example\.com: Invalid API key/);
  assert.equal(out.logs.length, 1);
  assert.match(out.logs[0], /^error \[email\] email not sent: .*Invalid API key$/);
  assert.ok(!out.logs[0].includes("123456") && !out.logs[0].includes("alice@"), "no code and no full address in the log");
});

test("an unexpected answer or a thrown send is a failure too", async () => {
  for (const send of [async () => undefined, async () => ({}), async () => ({ success: "yes" }), async () => { throw new Error("timeout"); }]) {
    const out = await quiet(() => deliverEmail({ ...base, apiKey: "ba_x" }, send));
    assert.ok(out.error instanceof Error, "rejected");
    assert.equal(out.logs.length, 1);
  }
});

test("without a key: refused in production, printed in development and in the local harness", async () => {
  const prod = await quiet(() => deliverEmail(base, async () => assert.fail("must not send")));
  assert.match(String(prod.error), /BETTER_AUTH_API_KEY is missing/);
  for (const opts of [{ ...base, production: false }, { ...base, logEmails: true }]) {
    const out = await quiet(() => deliverEmail(opts, async () => assert.fail("must not send")));
    assert.equal(out.error, undefined);
    assert.deepEqual(out.logs, ["info [dev email] email-verification code to alice@example.com: 123456"]);
  }
});

test("maskEmail", () => {
  assert.equal(maskEmail("alice@example.com"), "a***@example.com");
  assert.equal(maskEmail("not-an-email"), "***");
});
