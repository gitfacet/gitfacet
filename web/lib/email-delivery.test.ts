// No refused email is reported as sent: every failure is logged with its reason (no code, no full
// address) and thrown, and a Resend failure never falls back to Better Auth Infrastructure.
import { test } from "node:test";
import assert from "node:assert/strict";
import { deliverEmail, emailBackend, maskEmail, safeReason, type DeliveryOptions, type Senders } from "./email-delivery.ts";

const base: DeliveryOptions = {
  what: "sign-in code",
  to: "alice@example.com",
  devLine: "123456",
  backend: "smtp",
  production: true,
  logEmails: false,
};

const never = async () => assert.fail("must not be called");

async function run(opts: DeliveryOptions, send: Partial<Senders>) {
  const logs: string[] = [];
  const saved = { error: console.error, info: console.info };
  console.error = (...a: unknown[]) => void logs.push(`error ${a.join(" ")}`);
  console.info = (...a: unknown[]) => void logs.push(`info ${a.join(" ")}`);
  try {
    await deliverEmail(opts, { smtp: never, betterAuth: never, ...send });
    return { error: undefined as unknown, logs };
  } catch (error) {
    return { error, logs };
  } finally {
    Object.assign(console, saved);
  }
}

const clean = (line: string) => !line.includes("123456") && !line.includes("alice@");

test("emailBackend: SMTP first, then Better Auth Infrastructure, then none", () => {
  assert.equal(emailBackend({ smtp: true, betterAuthApiKey: "ba_x" }), "smtp");
  assert.equal(emailBackend({ smtp: false, betterAuthApiKey: "ba_x" }), "better-auth");
  assert.equal(emailBackend({ smtp: false, betterAuthApiKey: "" }), "none");
  assert.equal(emailBackend({ smtp: false }), "none");
});

test("SMTP accepted: resolves without logging", async () => {
  const out = await run(base, { smtp: async () => ({ messageId: "m1" }) });
  assert.equal(out.error, undefined);
  assert.deepEqual(out.logs, []);
});

test("SMTP refused: logged with its reason and thrown, no fallback to Better Auth Infrastructure", async () => {
  const out = await run(base, {
    smtp: async () => {
      throw new Error("Invalid login: 535 Authentication credentials invalid");
    },
    betterAuth: never,
  });
  assert.ok(out.error instanceof Error);
  assert.match(String(out.error), /email not sent: sign-in code to a\*\*\*@example\.com: Resend SMTP relay: Invalid login: 535/);
  assert.equal(out.logs.length, 1);
  assert.match(out.logs[0], /^error \[email\] email not sent: /);
  assert.ok(clean(out.logs[0]));
});

test("SMTP refusal quoting the recipient or the code: both removed from the log", async () => {
  const out = await run(base, {
    smtp: async () => {
      throw new Error("Can't send mail - all recipients were rejected: 550 <alice@example.com> code 123456");
    },
  });
  assert.equal(out.logs.length, 1);
  assert.ok(clean(out.logs[0]), out.logs[0]);
  assert.match(out.logs[0], /a\*\*\*@example\.com.*\[redacted\]/);
});

test("Better Auth Infrastructure refused (invalid API key): logged and thrown", async () => {
  const out = await run({ ...base, backend: "better-auth" }, { betterAuth: async () => ({ success: false, error: "Invalid API key" }) });
  assert.match(String(out.error), /Better Auth Infrastructure: Invalid API key/);
  assert.equal(out.logs.length, 1);
  assert.ok(clean(out.logs[0]));
});

test("Better Auth Infrastructure: unexpected answer or thrown send is a failure too", async () => {
  for (const betterAuth of [
    async () => undefined,
    async () => ({}),
    async () => ({ success: "yes" }),
    async () => {
      throw new Error("timeout");
    },
  ]) {
    const out = await run({ ...base, backend: "better-auth" }, { betterAuth });
    assert.ok(out.error instanceof Error);
    assert.equal(out.logs.length, 1);
  }
});

test("Better Auth Infrastructure accepted: resolves without logging", async () => {
  const out = await run({ ...base, backend: "better-auth" }, { betterAuth: async () => ({ success: true, messageId: "m1" }) });
  assert.equal(out.error, undefined);
  assert.deepEqual(out.logs, []);
});

test("no email service: refused and logged in production, printed in development and in the local harness", async () => {
  const prod = await run({ ...base, backend: "none" }, {});
  assert.match(String(prod.error), /neither SMTP_PASSWORD \(Resend\) nor BETTER_AUTH_API_KEY is set/);
  assert.equal(prod.logs.length, 1);
  for (const opts of [{ ...base, backend: "none" as const, production: false }, { ...base, backend: "none" as const, logEmails: true }]) {
    const out = await run(opts, {});
    assert.equal(out.error, undefined);
    assert.deepEqual(out.logs, ["info [dev email] sign-in code to alice@example.com: 123456"]);
  }
});

test("maskEmail and safeReason", () => {
  assert.equal(maskEmail("alice@example.com"), "a***@example.com");
  assert.equal(maskEmail("not-an-email"), "***");
  assert.equal(safeReason("  "), "unknown error");
  assert.equal(safeReason("x".repeat(400)).length, 301);
  assert.equal(safeReason("to bob@x.io and <carol@y.org>: code 42", "42"), "to b***@x.io and <c***@y.org>: code [redacted]");
});
