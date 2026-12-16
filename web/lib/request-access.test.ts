// Invite-only beta: request-access validation, the Slack message, and who may still create an account.
import { test } from "node:test";
import assert from "node:assert/strict";
import { REASON_MAX, escapeSlack, isInvitationRedirect, parseAccessRequest, slackMessage } from "./request-access.ts";

test("accepts an email alone, trimmed", () => {
  assert.deepEqual(parseAccessRequest({ email: "  ada@example.com " }), { ok: true, request: { email: "ada@example.com", reason: "" } });
});

test("keeps the optional reason", () => {
  const r = parseAccessRequest({ email: "ada@example.com", reason: " Agents on our monorepo " });
  assert.deepEqual(r, { ok: true, request: { email: "ada@example.com", reason: "Agents on our monorepo" } });
});

test("refuses a missing or malformed email", () => {
  for (const email of [undefined, "", "ada", "ada@", "@example.com", "ada@example", "a da@example.com", "<!channel>@x.io", 42]) {
    assert.equal(parseAccessRequest({ email }).ok, false, String(email));
  }
});

test("refuses an overlong reason", () => {
  assert.equal(parseAccessRequest({ email: "ada@example.com", reason: "x".repeat(REASON_MAX + 1) }).ok, false);
  assert.equal(parseAccessRequest({ email: "ada@example.com", reason: "x".repeat(REASON_MAX) }).ok, true);
});

test("Slack text cannot ping the channel or hide a link", () => {
  assert.equal(escapeSlack("<!channel> <https://evil|ok> & co"), "&lt;!channel&gt; &lt;https://evil|ok&gt; &amp; co");
  const text = slackMessage({ email: "ada@example.com", reason: "hi <!here>\nsecond line" });
  assert.ok(!text.includes("<!here>"));
  assert.match(text, /ada@example\.com/);
  assert.match(text, />hi &lt;!here&gt;\n>second line/);
});

test("Slack text omits the reason section when empty", () => {
  assert.ok(!slackMessage({ email: "ada@example.com", reason: "" }).includes("interested"));
});

test("only invitation links may still open account creation", () => {
  assert.equal(isInvitationRedirect("/accept-invitation/inv_123"), true);
  assert.equal(isInvitationRedirect("https://gitfacet.com/accept-invitation/inv_123"), true);
  assert.equal(isInvitationRedirect("/enroll/abc123"), true);
  for (const raw of [null, undefined, "", "/", "/onboarding", "/accept-invitation/", "/accept-invitation/a/b", "//evil.com/accept-invitation/x", "/oauth/consent", "/enroll/", "/enroll/a/b"]) {
    assert.equal(isInvitationRedirect(raw), false, String(raw));
  }
});
