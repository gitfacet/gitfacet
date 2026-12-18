import assert from "node:assert/strict";
import test from "node:test";
import { submitPublicForm } from "./public-forms.ts";

const origin = "https://example.test";
function request(fields: Record<string, string>, from = origin) {
  return new Request(origin + "/api/forms", {
    method: "POST", headers: { origin: from, "x-forwarded-for": "1.1.1.1" },
    body: new URLSearchParams({ email: "a@example.test", message: "question", ...fields }),
  });
}

test("forms validate origin, size, spam and fields before any delivery", async () => {
  const deps = { origin, take: async () => assert.fail("unexpected count"), send: async () => assert.fail("unexpected post") };
  for (const form of ["pricing", "access"]) {
    assert.equal((await submitPublicForm(request({ form }, "https://other.test"), deps)).status, 403);
    assert.equal((await submitPublicForm(request({ form, website: "spam" }), deps)).status, 200);
    assert.equal((await submitPublicForm(request({ form, email: "invalid" }), deps)).status, 400);
    assert.equal((await submitPublicForm(request({ form, message: "x".repeat(65536) }), deps)).status, 413);
  }
  assert.equal((await submitPublicForm(request({ form: "other" }), deps)).status, 400);
});

test("each form returns HTTP 429 and the remaining delay before posting", async () => {
  const deliveries: string[] = [];
  for (const form of ["pricing", "access"]) {
    for (const allowed of [true, false]) {
      const result = await submitPublicForm(request({ form }), {
        origin,
        async take(scope, address) {
          assert.equal(scope, form);
          assert.equal(address, "unknown");
          return allowed ? { allowed: true, retryAfter: null } : { allowed: false, retryAfter: 45 };
        },
        async send(kind, message) {
          assert.match(message, /a@example.test/);
          deliveries.push(kind);
        },
      });
      assert.equal(result.status, allowed ? 200 : 429);
      assert.equal(result.headers.get("retry-after"), allowed ? null : "45");
    }
  }
  assert.deepEqual(deliveries, ["pricing", "access"]);
});

test("delivery failures log only safe diagnostics and keep the public response generic", async () => {
  for (const [failure, reason] of [
    [new Error("SLACK_BOT_TOKEN is not set"), "missing_token"],
    [new Error("invalid_auth"), "invalid_auth"],
    [new Error("channel_not_found"), "channel_not_found"],
    [new Error("HTTP 503"), "http_503"],
    [new DOMException("request timed out", "TimeoutError"), "timeout"],
    [new TypeError("fetch failed: private URL"), "network_error"],
    [new Error("secret-token a@example.test"), "unknown"],
    ["private message", "unknown"],
  ] as const) {
    const lines: string[] = [];
    const result = await submitPublicForm(request({ form: "access" }), {
      origin, take: async () => ({ allowed: true, retryAfter: null }),
      async send() { throw failure; },
      log: line => lines.push(line),
    });
    assert.equal(result.status, 503);
    assert.deepEqual(await result.json(), { status: "error", error: "We couldn't record your request. Please try again later." });
    assert.deepEqual(lines.map(line => JSON.parse(line)), [{ event: "public_form.delivery_failed", form: "access", reason }]);
  }
});
