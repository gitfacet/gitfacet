import { test } from "node:test";
import assert from "node:assert/strict";
import { CONTACT_MESSAGE_MAX, contactSlackMessage, escapeSlack, parseContactForm } from "./contact.ts";

const form = (fields: Record<string, string>) => {
  const f = new FormData();
  for (const [k, v] of Object.entries(fields)) f.set(k, v);
  return f;
};

test("parseContactForm: accepts a trimmed email and message", () => {
  assert.deepEqual(parseContactForm(form({ email: "  ada@acme.com ", message: " We have 80 people. " })), {
    ok: true,
    request: { email: "ada@acme.com", message: "We have 80 people." },
  });
});

test("parseContactForm: refuses a bad email, an empty or too long message", () => {
  for (const email of ["", "ada", "ada@acme", "a da@acme.com", "<ada@acme.com>"]) {
    const r = parseContactForm(form({ email, message: "hi" }));
    assert.ok(!r.ok && "field" in r && r.field === "email", email);
  }
  const empty = parseContactForm(form({ email: "ada@acme.com", message: "   " }));
  assert.ok(!empty.ok && "field" in empty && empty.field === "message");
  const long = parseContactForm(form({ email: "ada@acme.com", message: "x".repeat(CONTACT_MESSAGE_MAX + 1) }));
  assert.ok(!long.ok && "field" in long && long.field === "message");
});

test("parseContactForm: a filled honeypot is spam", () => {
  assert.deepEqual(parseContactForm(form({ email: "ada@acme.com", message: "hi", website: "http://spam" })), { ok: false, spam: true });
});

test("escapeSlack: no mentions or disguised links", () => {
  assert.equal(escapeSlack("<!channel> & <https://evil|ok>"), "&lt;!channel&gt; &amp; &lt;https://evil|ok&gt;");
});

test("contactSlackMessage: email and quoted, escaped message", () => {
  const m = contactSlackMessage({ email: "ada@acme.com", message: "80 people\n<!here> please" });
  assert.ok(m.includes("*Email:* ada@acme.com"));
  assert.ok(m.includes(">80 people\n>&lt;!here&gt; please"));
  assert.ok(!m.includes("<!here>"));
});
